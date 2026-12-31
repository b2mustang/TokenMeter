//! Usage grouped by model and by caller-supplied time buckets.
use std::collections::BTreeMap;

use super::{UsageSummary, scan_event};
use crate::storage::{Store, StoreError};
use rusqlite::params;
use uuid::Uuid;

/// Enough for a year of days with room for a partial week on each side.
pub const MAX_BUCKETS: usize = 400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageGroup {
    /// The registered model name. `None` when the source did not report one.
    pub model: Option<String>,
    /// Index into the supplied buckets. `None` when the event has no known time.
    pub bucket: Option<usize>,
    pub summary: UsageSummary,
}

/// The first and last of 2 to `MAX_BUCKETS + 1` strictly increasing boundaries.
pub(crate) fn check_boundaries(boundaries: &[i64]) -> Result<(i64, i64), StoreError> {
    match boundaries {
        [first, .., last]
            if boundaries.len() <= MAX_BUCKETS + 1 && boundaries.is_sorted_by(|a, b| a < b) =>
        {
            Ok((*first, *last))
        }
        _ => Err(StoreError::Invalid),
    }
}

impl Store {
    /// Group canonical events between consecutive UTC boundaries. The caller
    /// derives the boundaries from its timezone, including its DST rules. Events
    /// outside them are omitted. Events without a known time are always returned.
    pub fn usage_breakdown(
        &self,
        scope: Uuid,
        host: Uuid,
        boundaries: &[i64],
    ) -> Result<Vec<UsageGroup>, StoreError> {
        let (first, last) = check_boundaries(boundaries)?;
        let mut statement = self.conn.prepare_cached(
            "SELECT quality,unresolved_overlap,outcome,input_total,output_total,cache_read,cache_write,
                    reasoning,normalized_total,event_at_ms,display_name
             FROM usage_events LEFT JOIN models USING(model_id)
             WHERE scope_id=?1 AND host_id=?2
               AND (event_at_ms IS NULL OR (event_at_ms>=?3 AND event_at_ms<?4))",
        )?;
        let mut rows =
            statement.query(params![scope.to_string(), host.to_string(), first, last])?;
        let mut groups = BTreeMap::<(Option<usize>, Option<String>), UsageSummary>::new();
        while let Some(row) = rows.next()? {
            let at: Option<i64> = row.get(9)?;
            let bucket = at.map(|at| boundaries.partition_point(|&edge| edge <= at) - 1);
            scan_event(row, groups.entry((bucket, row.get(10)?)).or_default())?;
        }
        Ok(groups
            .into_iter()
            .map(|((bucket, model), summary)| UsageGroup {
                model,
                bucket,
                summary,
            })
            .collect())
    }
}
