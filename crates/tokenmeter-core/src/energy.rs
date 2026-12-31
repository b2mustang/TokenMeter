//! Scoped sensor and price contracts. The reference arithmetic operates on a
//! single sensor interval and a single currency.
mod cloud;
mod history;
pub mod records;
use crate::storage::{Store, StoreError};
pub use cloud::{CloudAssumption, CloudCost, CloudEnergy};
pub(crate) use cloud::{CloudEstimator, CloudTotals};
pub use history::EnergyGroup;
pub use iso_currency::Currency;
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensorKind {
    Gpu,
    Cpu,
    SystemWall,
    Other,
}
#[derive(Debug, Clone)]
pub struct SensorDescriptor {
    pub id: Uuid,
    pub host: Uuid,
    pub coverage_group: Uuid,
    pub kind: SensorKind,
    pub counter_modulus_uwh: Option<i64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    Valid,
    Gap,
    Reset,
    PermissionDenied,
    Unsupported,
}
#[derive(Debug, Clone)]
pub struct PowerSample {
    pub sensor: Uuid,
    pub epoch: Uuid,
    pub utc_ms: i64,
    pub monotonic_ns: i64,
    pub power_mw: Option<i64>,
    pub counter_uwh: Option<i64>,
    pub quality: Quality,
}
pub trait TelemetryCollector {
    fn discover(&self) -> Result<Vec<SensorDescriptor>, crate::usage::CollectorError>;
    fn sample(&self, sensor: Uuid) -> Result<PowerSample, crate::usage::CollectorError>;
}

fn round_even(numerator: i128, divisor: i128) -> Result<i64, StoreError> {
    let quotient = numerator / divisor;
    let remainder = (numerator % divisor) * 2;
    let increment = remainder > divisor || (remainder == divisor && quotient % 2 == 1);
    i64::try_from(quotient + i128::from(increment)).map_err(|_| StoreError::Invalid)
}

/// Prefer a sensor's hardware energy delta. For a decreasing counter the
/// caller must independently verify continuity and the rollover modulus.
pub fn interval_uwh(
    sensor: &SensorDescriptor,
    first: &PowerSample,
    last: &PowerSample,
    max_gap_ns: i64,
    verified_rollover: bool,
) -> Result<Option<i64>, StoreError> {
    if first.sensor != sensor.id
        || last.sensor != sensor.id
        || max_gap_ns <= 0
        || first.monotonic_ns < 0
        || last.monotonic_ns < 0
        || sensor.counter_modulus_uwh.is_some_and(|v| v <= 0)
    {
        return Err(StoreError::Invalid);
    }
    if [
        first.power_mw,
        last.power_mw,
        first.counter_uwh,
        last.counter_uwh,
    ]
    .into_iter()
    .flatten()
    .any(|v| v < 0)
    {
        return Err(StoreError::Invalid);
    }
    let elapsed = last.monotonic_ns - first.monotonic_ns;
    if first.epoch != last.epoch
        || first.quality != Quality::Valid
        || last.quality != Quality::Valid
        || elapsed <= 0
        || elapsed > max_gap_ns
    {
        return Ok(None);
    }
    if let (Some(a), Some(b)) = (first.counter_uwh, last.counter_uwh) {
        if sensor.counter_modulus_uwh.is_some_and(|m| a >= m || b >= m) {
            return Err(StoreError::Invalid);
        }
        if b >= a {
            return Ok(Some(b - a));
        }
        return Ok(sensor
            .counter_modulus_uwh
            .filter(|_| verified_rollover)
            .map(|m| (m - a) + b));
    }
    match (first.power_mw, last.power_mw) {
        (Some(a), Some(b)) => round_even(
            (i128::from(a) + i128::from(b)) * i128::from(elapsed),
            7_200_000_000,
        )
        .map(Some),
        _ => Ok(None),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateSeries {
    LocalBill,
    CloudAssumption,
}
impl RateSeries {
    fn key(self) -> &'static str {
        match self {
            Self::LocalBill => "local_bill",
            Self::CloudAssumption => "cloud_assumption",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateSource {
    Bill,
    Assumption,
    Research,
}
impl RateSource {
    fn key(self) -> &'static str {
        match self {
            Self::Bill => "user_bill",
            Self::Assumption => "user_assumption",
            Self::Research => "research",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaxTreatment {
    Included,
    Excluded,
    Unknown,
}
impl TaxTreatment {
    fn key(self) -> &'static str {
        match self {
            Self::Included => "included",
            Self::Excluded => "excluded",
            Self::Unknown => "unknown",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElectricityRate {
    pub id: Uuid,
    pub series: RateSeries,
    pub from_ms: i64,
    pub currency: Currency,
    pub micros_per_kwh: i64,
    pub source: RateSource,
    pub taxes: TaxTreatment,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CostRange {
    pub rate: ElectricityRate,
    pub low_micros: i64,
    pub high_micros: i64,
}
pub trait RateRepository {
    fn rate_at(
        &self,
        series: RateSeries,
        at_ms: i64,
    ) -> Result<Option<ElectricityRate>, StoreError>;
}
impl RateRepository for Store {
    fn rate_at(
        &self,
        series: RateSeries,
        at_ms: i64,
    ) -> Result<Option<ElectricityRate>, StoreError> {
        rate_in_connection(&self.conn, series, at_ms)
    }
}
fn rate_in_connection(
    conn: &rusqlite::Connection,
    series: RateSeries,
    at_ms: i64,
) -> Result<Option<ElectricityRate>, StoreError> {
    let mut query=conn.prepare("SELECT rate_id,effective_from_ms,currency,micros_per_kwh,source_kind,tax_treatment FROM electricity_rates WHERE rate_series=? AND effective_from_ms<=? ORDER BY effective_from_ms DESC LIMIT 1")?;
    let mut rows = query.query(params![series.key(), at_ms])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let source = match row.get::<_, String>(4)?.as_str() {
        "user_bill" => RateSource::Bill,
        "user_assumption" => RateSource::Assumption,
        "research" => RateSource::Research,
        _ => return Err(StoreError::Invalid),
    };
    let taxes = match row.get::<_, String>(5)?.as_str() {
        "included" => TaxTreatment::Included,
        "excluded" => TaxTreatment::Excluded,
        "unknown" => TaxTreatment::Unknown,
        _ => return Err(StoreError::Invalid),
    };
    Ok(Some(ElectricityRate {
        id: Uuid::parse_str(&row.get::<_, String>(0)?).map_err(|_| StoreError::Invalid)?,
        series,
        from_ms: row.get(1)?,
        currency: Currency::from_code(&row.get::<_, String>(2)?).ok_or(StoreError::Invalid)?,
        micros_per_kwh: row.get(3)?,
        source,
        taxes,
    }))
}
impl Store {
    pub fn append_rate(
        &mut self,
        rate: &ElectricityRate,
        created_at_ms: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute("INSERT INTO electricity_rates(rate_id,rate_series,effective_from_ms,currency,micros_per_kwh,source_kind,tax_treatment,created_at_ms) VALUES(?,?,?,?,?,?,?,?)",
           params![rate.id.to_string(),rate.series.key(),rate.from_ms,rate.currency.code(),rate.micros_per_kwh,rate.source.key(),rate.taxes.key(),created_at_ms])?;
        Ok(())
    }
    /// Price one measured interval [start,end), or a point observation. A rate
    /// boundary requires measured subintervals from the caller.
    pub fn price_energy(
        &self,
        series: RateSeries,
        start_ms: i64,
        end_ms: Option<i64>,
        low_uwh: i64,
        high_uwh: i64,
    ) -> Result<Option<CostRange>, StoreError> {
        let read = self.conn.unchecked_transaction()?;
        let result = price_in_connection(&read, series, start_ms, end_ms, low_uwh, high_uwh)?;
        read.commit()?;
        Ok(result)
    }
}
pub(super) fn price_in_connection(
    conn: &rusqlite::Connection,
    series: RateSeries,
    start_ms: i64,
    end_ms: Option<i64>,
    low_uwh: i64,
    high_uwh: i64,
) -> Result<Option<CostRange>, StoreError> {
    if low_uwh < 0 || high_uwh < low_uwh || end_ms.is_some_and(|end| end <= start_ms) {
        return Err(StoreError::Invalid);
    }
    let Some(rate) = rate_in_connection(conn, series, start_ms)? else {
        return Ok(None);
    };
    if let Some(end) = end_ms {
        let boundary:Option<i64>=conn.query_row("SELECT effective_from_ms FROM electricity_rates WHERE rate_series=? AND effective_from_ms>? AND effective_from_ms<? LIMIT 1",params![series.key(),start_ms,end],|r|r.get(0)).optional()?;
        if boundary.is_some() {
            return Ok(None);
        }
    }
    let cost = |uwh: i64| {
        round_even(
            i128::from(uwh) * i128::from(rate.micros_per_kwh),
            1_000_000_000,
        )
    };
    Ok(Some(CostRange {
        low_micros: cost(low_uwh)?,
        high_micros: cost(high_uwh)?,
        rate,
    }))
}
