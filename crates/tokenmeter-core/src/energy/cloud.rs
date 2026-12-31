//! Energy of cloud requests, by an assumption that the user has entered.
//! TokenMeter includes no figures of its own, and nothing here is measured.
use rusqlite::Connection;

use super::{Currency, RateSeries, round_even};
use crate::pricing::undated;
use crate::storage::StoreError;
use crate::usage::TokenCounts;

/// Energy per token in billionths of a watt-hour, which is the same number as
/// millionths of a watt-hour per 1,000 tokens. Each pair is a low and a high.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CloudAssumption {
    /// None applies to every cloud model without an entry of its own.
    pub model: Option<String>,
    pub output_nwh: (i64, i64),
    /// For input that was not read from a cache.
    pub input_nwh: (i64, i64),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CloudCost {
    pub currency: Currency,
    pub low_micros: i64,
    pub high_micros: i64,
}

/// The estimate for a group of requests.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CloudEnergy {
    pub low_nwh: i128,
    pub high_nwh: i128,
    pub estimated: usize,
    /// Requests that no assumption covers, or without one of the counts.
    pub left_out: usize,
    pub costs: Vec<CloudCost>,
    /// Estimated requests from before the first cloud rate, or without a time.
    pub without_rate: usize,
}

/// The user's assumptions and cloud rates, ready to apply to single requests.
pub(crate) struct CloudEstimator<'a> {
    assumptions: &'a [CloudAssumption],
    /// Start, currency and price per kWh, in order of the start.
    rates: Vec<(i64, Currency, i64)>,
}

/// A group before its costs are rounded, once each and not per request.
#[derive(Default)]
pub(crate) struct CloudTotals {
    energy: CloudEnergy,
    costs: Vec<(Currency, i128, i128)>,
}

/// Billionths of a watt-hour in one kilowatt-hour.
const NWH_PER_KWH: i128 = 1_000_000_000_000;

impl<'a> CloudEstimator<'a> {
    pub(crate) fn new(
        conn: &Connection,
        assumptions: &'a [CloudAssumption],
    ) -> Result<Self, StoreError> {
        let mut rates = Vec::new();
        if !assumptions.is_empty() {
            let mut statement = conn.prepare_cached(
                "SELECT effective_from_ms,currency,micros_per_kwh FROM electricity_rates
                 WHERE rate_series=?1 ORDER BY effective_from_ms",
            )?;
            let mut rows = statement.query([RateSeries::CloudAssumption.key()])?;
            while let Some(row) = rows.next()? {
                let code: String = row.get(1)?;
                let currency = Currency::from_code(&code).ok_or(StoreError::Schema)?;
                rates.push((row.get(0)?, currency, row.get(2)?));
            }
        }
        Ok(Self { assumptions, rates })
    }

    /// None while there is no assumption.
    pub(crate) fn totals(&self) -> Option<CloudTotals> {
        (!self.assumptions.is_empty()).then(CloudTotals::default)
    }

    fn assumption(&self, model: Option<&str>) -> Option<&CloudAssumption> {
        let named = model.and_then(|model| {
            let entry = |name: &str| {
                self.assumptions
                    .iter()
                    .find(|a| a.model.as_deref() == Some(name))
            };
            entry(model).or_else(|| entry(undated(model)))
        });
        named.or_else(|| self.assumptions.iter().find(|a| a.model.is_none()))
    }

    /// The energy of one request as a low and a high.
    fn energy(&self, model: Option<&str>, counts: &TokenCounts) -> Option<(i128, i128)> {
        let assumption = self.assumption(model)?;
        let output = counts.output_total?;
        let input = match assumption.input_nwh {
            // The count does not matter when it is assumed to need no energy.
            (0, 0) => 0,
            _ => counts.input_total? - counts.cache_read?,
        };
        let nwh = |output_nwh: i64, input_nwh: i64| {
            i128::from(output) * i128::from(output_nwh) + i128::from(input) * i128::from(input_nwh)
        };
        Some((
            nwh(assumption.output_nwh.0, assumption.input_nwh.0),
            nwh(assumption.output_nwh.1, assumption.input_nwh.1),
        ))
    }

    pub(crate) fn add(
        &self,
        totals: &mut CloudTotals,
        model: Option<&str>,
        at_ms: Option<i64>,
        counts: &TokenCounts,
    ) {
        let Some((low, high)) = self.energy(model, counts) else {
            totals.energy.left_out += 1;
            return;
        };
        totals.energy.estimated += 1;
        totals.energy.low_nwh = totals.energy.low_nwh.saturating_add(low);
        totals.energy.high_nwh = totals.energy.high_nwh.saturating_add(high);
        let rate = at_ms.and_then(|at| {
            let started = self.rates.partition_point(|&(from, ..)| from <= at);
            self.rates[..started].last()
        });
        let Some(&(_, currency, micros_per_kwh)) = rate else {
            totals.energy.without_rate += 1;
            return;
        };
        // Damaged records can hold absurd counts. They must not end in a crash.
        let price = |nwh: i128| nwh.saturating_mul(i128::from(micros_per_kwh));
        let index = totals.costs.iter().position(|(c, ..)| *c == currency);
        let index = index.unwrap_or_else(|| {
            totals.costs.push((currency, 0, 0));
            totals.costs.len() - 1
        });
        let (_, low_total, high_total) = &mut totals.costs[index];
        *low_total = low_total.saturating_add(price(low));
        *high_total = high_total.saturating_add(price(high));
    }
}

impl CloudTotals {
    pub(crate) fn finish(self) -> CloudEnergy {
        let micros = |product| round_even(product, NWH_PER_KWH).unwrap_or(i64::MAX);
        CloudEnergy {
            costs: (self.costs.into_iter())
                .map(|(currency, low, high)| CloudCost {
                    currency,
                    low_micros: micros(low),
                    high_micros: micros(high),
                })
                .collect(),
            ..self.energy
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE_CHANGES_AT: i64 = 1_000;

    fn assumption(model: Option<&str>, output: (i64, i64), input: (i64, i64)) -> CloudAssumption {
        CloudAssumption {
            model: model.map(str::to_owned),
            output_nwh: output,
            input_nwh: input,
        }
    }

    fn counts(input: i64, cached: i64, output: i64) -> TokenCounts {
        TokenCounts {
            input_total: Some(input),
            cache_read: Some(cached),
            output_total: Some(output),
            ..Default::default()
        }
    }

    #[test]
    fn the_most_specific_assumption_applies() {
        let list = [
            assumption(None, (1, 2), (0, 0)),
            assumption(Some("claude-haiku-4-5"), (3, 4), (0, 0)),
            assumption(Some("claude-haiku-4-5-20251001"), (5, 6), (0, 0)),
        ];
        let estimator = |assumptions| CloudEstimator {
            assumptions,
            rates: Vec::new(),
        };
        let low = |assumptions, model| {
            let energy = estimator(assumptions).energy(model, &counts(0, 0, 10));
            energy.map(|(low, _)| low)
        };
        assert_eq!(low(&list, Some("claude-haiku-4-5-20251001")), Some(50));
        assert_eq!(low(&list[..2], Some("claude-haiku-4-5-20251001")), Some(30));
        assert_eq!(low(&list, Some("claude-haiku-4-5")), Some(30));
        assert_eq!(low(&list, Some("claude-haiku-4-6")), Some(10));
        assert_eq!(low(&list, None), Some(10));
        assert_eq!(low(&list[1..], Some("claude-haiku-4-6")), None);
        assert!(estimator(&[]).totals().is_none());
    }

    #[test]
    fn a_range_is_priced_at_the_rate_of_each_request() {
        // 0.5 to 1.5 Wh per 1,000 output tokens, and a fifth of that for input.
        let list = [assumption(None, (500_000, 1_500_000), (100_000, 300_000))];
        let estimator = CloudEstimator {
            assumptions: &list,
            rates: vec![
                (100, Currency::USD, 80_000),
                (RATE_CHANGES_AT, Currency::USD, 160_000),
                (2_000, Currency::EUR, 100_000),
            ],
        };
        let mut totals = estimator.totals().unwrap();
        // One million output tokens are 0.5 to 1.5 kWh.
        let million = counts(0, 0, 1_000_000);
        let times = [Some(999), Some(RATE_CHANGES_AT), Some(2_000), Some(99)];
        for at in times.into_iter().chain([None]) {
            estimator.add(&mut totals, None, at, &million);
        }
        // Input that was read from the cache needs no energy here.
        estimator.add(&mut totals, None, None, &counts(5_000, 4_000, 0));
        let mut unknown = million;
        unknown.output_total = None;
        estimator.add(&mut totals, None, Some(999), &unknown);
        let energy = totals.finish();
        assert_eq!(energy.low_nwh, 5 * 500_000_000_000 + 100_000_000);
        assert_eq!(energy.high_nwh, 5 * 1_500_000_000_000 + 300_000_000);
        assert_eq!(
            (energy.estimated, energy.left_out, energy.without_rate),
            (6, 1, 3)
        );
        let cost = |currency, low_micros, high_micros| CloudCost {
            currency,
            low_micros,
            high_micros,
        };
        assert_eq!(
            energy.costs,
            [
                cost(Currency::USD, 40_000 + 80_000, 120_000 + 240_000),
                cost(Currency::EUR, 50_000, 150_000),
            ]
        );
    }

    #[test]
    fn costs_are_rounded_once_and_absurd_counts_do_not_crash() {
        let list = [assumption(None, (1_000, 1_000), (0, 0))];
        let estimator = CloudEstimator {
            assumptions: &list,
            rates: vec![(0, Currency::USD, 100_000)],
        };
        let mut totals = estimator.totals().unwrap();
        // Each request costs 0.1 millionths. Rounded alone, all would vanish.
        for _ in 0..30 {
            estimator.add(&mut totals, None, Some(1), &counts(0, 0, 1_000));
        }
        assert_eq!(totals.finish().costs[0].low_micros, 3);
        let huge = [assumption(None, (i64::MAX, i64::MAX), (0, 0))];
        let estimator = CloudEstimator {
            assumptions: &huge,
            rates: vec![(0, Currency::USD, i64::MAX)],
        };
        let mut totals = estimator.totals().unwrap();
        for _ in 0..3 {
            estimator.add(&mut totals, None, Some(1), &counts(0, 0, i64::MAX));
        }
        assert_eq!(totals.finish().costs[0].high_micros, i64::MAX);
    }

    #[test]
    fn missing_input_matters_only_when_input_counts() {
        let mut partial = counts(10, 0, 10);
        partial.cache_read = None;
        for (input, expected) in [((0, 0), Some((10, 10))), ((0, 1), None)] {
            let list = [assumption(None, (1, 1), input)];
            let estimator = CloudEstimator {
                assumptions: &list,
                rates: Vec::new(),
            };
            assert_eq!(estimator.energy(None, &partial), expected);
        }
    }
}
