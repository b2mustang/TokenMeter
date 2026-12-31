//! Stored local energy by sensor and time bucket, priced at the local rate that
//! applied when it was used.
use std::collections::BTreeMap;

use iso_currency::Currency;
use rusqlite::{TransactionBehavior, params};
use uuid::Uuid;

use super::{RateSeries, price_in_connection};
use crate::storage::{Store, StoreError};
use crate::usage_store::check_boundaries;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnergyGroup {
    pub sensor: Uuid,
    /// Sensors that share a group can overlap. Never add their energy.
    pub coverage_group: Uuid,
    /// `gpu`, `cpu`, `system_wall` or `other`.
    pub kind: String,
    pub bucket: usize,
    pub uwh: i64,
    /// Measured time. The rest of the bucket is unknown, not zero.
    pub covered_ns: i64,
    /// Local electricity cost in millionths, one entry per currency.
    pub costs: Vec<(Currency, i64)>,
    /// Energy with no applicable rate.
    pub unpriced_uwh: i64,
}

impl Store {
    /// Delete all energy measured on one host, with its costs and raw samples.
    /// Sensors and rates remain.
    pub fn delete_energy_history(&mut self, host: Uuid) -> Result<usize, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let host = host.to_string();
        tx.execute(
            "DELETE FROM power_samples WHERE sensor_id IN (SELECT sensor_id FROM sensors WHERE host_id=?1)",
            [&host],
        )?;
        let rows = tx.execute(
            "DELETE FROM energy_estimates WHERE kind='local' AND host_id=?1",
            [&host],
        )?;
        tx.commit()?;
        Ok(rows)
    }

    /// Energy measured on one host between consecutive UTC boundaries. A row is
    /// counted in the bucket where it starts.
    pub fn energy_breakdown(
        &self,
        host: Uuid,
        boundaries: &[i64],
    ) -> Result<Vec<EnergyGroup>, StoreError> {
        let (first, last) = check_boundaries(boundaries)?;
        // One snapshot for the rows and for the rates that price them.
        let read = self.conn.unchecked_transaction()?;
        let mut statement = read.prepare_cached(
            "SELECT s.sensor_id,s.coverage_group,s.kind,e.start_at_ms,e.end_at_ms,e.measured_uwh,
                    COALESCE(e.covered_duration_ns,0)
             FROM energy_estimates e JOIN sensors s USING(sensor_id)
             WHERE e.kind='local' AND e.host_id=?1 AND e.measured_uwh IS NOT NULL
               AND e.start_at_ms>=?2 AND e.start_at_ms<?3",
        )?;
        let mut rows = statement.query(params![host.to_string(), first, last])?;
        let mut groups = BTreeMap::<(Uuid, usize), EnergyGroup>::new();
        while let Some(row) = rows.next()? {
            let id = |value: String| Uuid::parse_str(&value).map_err(|_| StoreError::Schema);
            let sensor = id(row.get(0)?)?;
            let (start, end): (i64, i64) = (row.get(3)?, row.get(4)?);
            let uwh: i64 = row.get(5)?;
            let covered: i64 = row.get(6)?;
            let bucket = boundaries.partition_point(|&edge| edge <= start) - 1;
            let group = match groups.entry((sensor, bucket)) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => entry.insert(EnergyGroup {
                    sensor,
                    coverage_group: id(row.get(1)?)?,
                    kind: row.get(2)?,
                    bucket,
                    uwh: 0,
                    covered_ns: 0,
                    costs: Vec::new(),
                    unpriced_uwh: 0,
                }),
            };
            let add = |total: &mut i64, value: i64| {
                *total = total.checked_add(value).ok_or(StoreError::Invalid)?;
                Ok::<_, StoreError>(())
            };
            add(&mut group.uwh, uwh)?;
            add(&mut group.covered_ns, covered)?;
            let cost =
                price_in_connection(&read, RateSeries::LocalBill, start, Some(end), uwh, uwh)?;
            match cost {
                None => add(&mut group.unpriced_uwh, uwh)?,
                Some(cost) => {
                    let currency = cost.rate.currency;
                    match group.costs.iter_mut().find(|(c, _)| *c == currency) {
                        Some((_, total)) => add(total, cost.low_micros)?,
                        None => group.costs.push((currency, cost.low_micros)),
                    }
                }
            }
        }
        Ok(groups.into_values().collect())
    }
}
