//! Stored local energy by sensor and time bucket, priced at the local rate that
//! applied when it was used.
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use iso_currency::Currency;
use rusqlite::{TransactionBehavior, params};
use uuid::Uuid;

use super::{RateSeries, price_in_connection};
use crate::storage::{Store, StoreError};
use crate::usage_store::{check_boundaries, check_periods};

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

fn add(total: &mut i64, value: i64) -> Result<(), StoreError> {
    *total = total.checked_add(value).ok_or(StoreError::Invalid)?;
    Ok(())
}

impl EnergyGroup {
    fn add_cost(&mut self, currency: Currency, micros: i64) -> Result<(), StoreError> {
        match self.costs.iter_mut().find(|(c, _)| *c == currency) {
            Some((_, total)) => add(total, micros)?,
            None => self.costs.push((currency, micros)),
        }
        Ok(())
    }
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
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(EnergyGroup {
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
            add(&mut group.uwh, uwh)?;
            add(&mut group.covered_ns, covered)?;
            let cost =
                price_in_connection(&read, RateSeries::LocalBill, start, Some(end), uwh, uwh)?;
            match cost {
                None => add(&mut group.unpriced_uwh, uwh)?,
                Some(cost) => group.add_cost(cost.rate.currency, cost.low_micros)?,
            }
        }
        Ok(groups.into_values().collect())
    }

    /// Energy measured inside all given periods together, as bucket 0. The
    /// periods must be in order and must not overlap.
    pub fn energy_in_periods(
        &self,
        host: Uuid,
        periods: &[(i64, i64)],
    ) -> Result<Vec<EnergyGroup>, StoreError> {
        check_periods(periods.iter().copied())?;
        let mut sensors = BTreeMap::<Uuid, EnergyGroup>::new();
        for (start, end) in periods {
            for part in self.energy_breakdown(host, &[*start, *end])? {
                match sensors.entry(part.sensor) {
                    Entry::Vacant(entry) => {
                        entry.insert(part);
                    }
                    Entry::Occupied(entry) => {
                        let sum = entry.into_mut();
                        add(&mut sum.uwh, part.uwh)?;
                        add(&mut sum.covered_ns, part.covered_ns)?;
                        add(&mut sum.unpriced_uwh, part.unpriced_uwh)?;
                        for (currency, micros) in part.costs {
                            sum.add_cost(currency, micros)?;
                        }
                    }
                }
            }
        }
        Ok(sensors.into_values().collect())
    }
}
