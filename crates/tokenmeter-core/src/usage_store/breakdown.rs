//! Usage grouped by model and by caller-supplied time buckets.
use std::collections::BTreeMap;

use super::{UsageSummary, scan_event};
use crate::energy::{CloudAssumption, CloudEnergy, CloudEstimator, CloudTotals};
use crate::pricing::ListCost;
use crate::storage::{Store, StoreError};
use crate::usage::TokenCounts;
use rusqlite::params;
use uuid::Uuid;

/// Enough for a year of days with room for a partial week on each side.
pub const MAX_BUCKETS: usize = 400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageGroup {
    /// The registered model name, with its variant as `name:variant` if it has one.
    /// `None` when the source did not report a model.
    pub model: Option<String>,
    /// Index into the supplied buckets. `None` when the event has no known time.
    pub bucket: Option<usize>,
    pub summary: UsageSummary,
    /// What the included events would cost through the API. `None` when they ran
    /// on this computer.
    pub list_cost: Option<ListCost>,
    /// `None` when they ran on this computer, or without any assumption.
    pub cloud_energy: Option<CloudEnergy>,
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
        cloud: &[CloudAssumption],
    ) -> Result<Vec<UsageGroup>, StoreError> {
        let (first, last) = check_boundaries(boundaries)?;
        let cloud = CloudEstimator::new(&self.conn, cloud)?;
        let mut statement = self.conn.prepare_cached(
            "SELECT quality,unresolved_overlap,outcome,input_total,output_total,cache_read,cache_write,
                    reasoning,normalized_total,event_at_ms,
                    display_name || COALESCE(':' || models.revision,''),account_scopes.provider_id,
                    input_uncached,cache_write_5m,cache_write_1h
             FROM usage_events JOIN account_scopes USING(scope_id) LEFT JOIN models USING(model_id)
             WHERE scope_id=?1 AND host_id=?2
               AND (event_at_ms IS NULL OR (event_at_ms>=?3 AND event_at_ms<?4))",
        )?;
        let mut rows =
            statement.query(params![scope.to_string(), host.to_string(), first, last])?;
        let mut groups = BTreeMap::<(Option<usize>, Option<String>), (UsageSummary, _, _)>::new();
        while let Some(row) = rows.next()? {
            let at: Option<i64> = row.get(9)?;
            let bucket = at.map(|at| boundaries.partition_point(|&edge| edge <= at) - 1);
            let model: Option<String> = row.get(10)?;
            let provider: String = row.get(11)?;
            let (summary, cost, energy) =
                groups.entry((bucket, model.clone())).or_insert_with(|| {
                    // Only cloud providers have a price list. Energy on this
                    // computer is measured, so it is never estimated as well.
                    let cost = ListCost::new(&provider);
                    let energy = cost.as_ref().and_then(|_| cloud.totals());
                    (UsageSummary::default(), cost, energy)
                });
            let included = scan_event(row, summary)?;
            if let (true, Some(cost)) = (included, cost) {
                let counts = TokenCounts {
                    input_total: row.get(3)?,
                    output_total: row.get(4)?,
                    cache_read: row.get(5)?,
                    cache_write: row.get(6)?,
                    input_uncached: row.get(12)?,
                    cache_write_5m: row.get(13)?,
                    cache_write_1h: row.get(14)?,
                    ..Default::default()
                };
                cost.add(&provider, model.as_deref(), &counts);
                if let Some(energy) = energy {
                    cloud.add(energy, model.as_deref(), at, &counts);
                }
            }
        }
        Ok(groups
            .into_iter()
            .map(
                |((bucket, model), (summary, list_cost, energy))| UsageGroup {
                    model,
                    bucket,
                    summary,
                    list_cost,
                    cloud_energy: energy.map(CloudTotals::finish),
                },
            )
            .collect())
    }
}
