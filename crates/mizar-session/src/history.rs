//! Whether a cached history page is still current, and whether its seq was
//! rounded through `f64`. The on-disk page belongs to `mizar-store`.

/// `2^53`. Every integer above this is not an exact `f64`.
pub const SEQ_PRECISION_LIMIT: i64 = 9_007_199_254_740_992;

/// The fields a history pass reads off a cached page.
///
/// `synced_updated_at` is the session row's `updatedAt` (epoch milliseconds in
/// 1.0.4), not a log seq. `delivered_seq` is a log position and stays an `i64`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedHistory {
    pub synced_updated_at: Option<i64>,
    pub content_revision: Option<String>,
    pub delivered_seq: Option<i64>,
    pub seq_precision_fixed: Option<bool>,
}

impl CachedHistory {
    pub fn needs_seq_precision_repair(&self) -> bool {
        needs_seq_precision_repair(self.delivered_seq, self.seq_precision_fixed)
    }
}

/// `CachedConversation.needsSeqPrecisionRepair`.
///
/// A stored watermark above [`SEQ_PRECISION_LIMIT`] was rounded through `f64`
/// unless `seq_precision_fixed` is `true`. A missing flag is an old cache.
/// The limit itself is exact in `f64` and is left alone.
pub fn needs_seq_precision_repair(
    delivered_seq: Option<i64>,
    seq_precision_fixed: Option<bool>,
) -> bool {
    match delivered_seq {
        Some(seq) if seq > SEQ_PRECISION_LIMIT => seq_precision_fixed != Some(true),
        _ => false,
    }
}

/// `HistorySyncPolicy.isCurrent`.
///
/// The cache covers the row when it was synced at or after `updated_at`.
/// A non-blank `content_revision` must then match the cached revision exactly.
/// `None` or whitespace adds nothing, so an older host keeps the previous rule.
pub fn history_is_current(
    cached: Option<&CachedHistory>,
    updated_at: i64,
    content_revision: Option<&str>,
) -> bool {
    let Some(cached) = cached else {
        return false;
    };
    let Some(synced) = cached.synced_updated_at else {
        return false;
    };
    if synced < updated_at {
        return false;
    }
    match content_revision {
        Some(revision) if !revision.trim().is_empty() => {
            cached.content_revision.as_deref() == Some(revision)
        }
        _ => true,
    }
}

/// What the next `session.messages` read should claim.
///
/// `Unstated` omits `afterSeq`. `Empty` sends null and forces one full page.
/// `After` is a delta from a seq this phone actually holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessagesCursor {
    Unstated,
    Empty,
    After(i64),
}

impl MessagesCursor {
    /// A delta is not the head of history.
    pub fn is_delta(self) -> bool {
        matches!(self, Self::After(_))
    }

    /// `SessionMessagesCursor.resolving`.
    ///
    /// A seq that needs precision repair is not a position the host can
    /// continue from. One full page replaces it.
    pub fn resolving(page: Option<&CachedHistory>) -> Self {
        if page.is_some_and(CachedHistory::needs_seq_precision_repair) {
            return Self::Empty;
        }
        if let Some(held) = page.and_then(|page| page.delivered_seq) {
            return Self::After(held);
        }
        if page.is_none() {
            return Self::Empty;
        }
        Self::Unstated
    }
}
