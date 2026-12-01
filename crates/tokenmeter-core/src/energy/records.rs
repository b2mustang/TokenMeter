//! Persistence for one scoped measurement or estimate at a time. Numeric
//! results and versioned method identities come from an explicitly chosen source.
use super::{PowerSample, Quality, RateSeries, SensorDescriptor, SensorKind, price_in_connection};
use crate::storage::{Store, StoreError};
use crate::usage_store::EventRevision;
use iso_currency::Currency;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, named_params, params};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EnergyMethodKind {
    LocalIntegrated,
    LocalCounter,
    CloudResearch,
    UserAssumption,
}
impl EnergyMethodKind {
    fn key(self) -> &'static str {
        match self {
            Self::LocalIntegrated => "local_integrated",
            Self::LocalCounter => "local_counter",
            Self::CloudResearch => "cloud_research",
            Self::UserAssumption => "user_assumption",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EnergySource {
    Local {
        host: Uuid,
        sensor: Uuid,
        scope: Uuid,
    },
    Cloud {
        event: EventRevision,
        scope: Uuid,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EnergyValue {
    Measured(i64),
    Range { low_uwh: i64, high_uwh: i64 },
    Unavailable,
}

#[derive(Clone, Debug)]
pub struct EnergyEstimate {
    pub id: Uuid,
    pub identity: [u8; 32],
    pub method: Uuid,
    pub source: EnergySource,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    pub value: EnergyValue,
    pub partial: bool,
    pub covered_ns: Option<i64>,
    pub requested_ns: Option<i64>,
    pub revision: u32,
    pub calculated_at_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedCost {
    pub rate_id: Option<Uuid>,
    pub series: RateSeries,
    pub currency: Option<Currency>,
    pub low_micros: Option<i64>,
    pub high_micros: Option<i64>,
    pub partial: bool,
    pub calculated_at_ms: i64,
}

fn changed(rows: usize) -> Result<(), StoreError> {
    if rows == 1 {
        Ok(())
    } else {
        Err(StoreError::Conflict)
    }
}

fn sample_quality(quality: Quality) -> &'static str {
    match quality {
        Quality::Valid => "valid",
        Quality::Gap => "gap",
        Quality::Reset => "reset",
        Quality::PermissionDenied => "permission_denied",
        Quality::Unsupported => "unsupported",
    }
}

impl Store {
    /// The host must already exist in the local source registry. The scope
    /// identifies the measured device boundary, while the coverage group
    /// identifies possible overlap with other sensors.
    pub fn register_sensor(
        &mut self,
        source: Uuid,
        sensor: &SensorDescriptor,
        scope: Uuid,
        method: Uuid,
        source_version: u32,
        at_ms: i64,
    ) -> Result<(), StoreError> {
        if source_version == 0 {
            return Err(StoreError::Invalid);
        }
        let kind = match sensor.kind {
            SensorKind::Cpu => "cpu",
            SensorKind::Gpu => "gpu",
            SensorKind::SystemWall => "system_wall",
            SensorKind::Other => "other",
        };
        changed(self.conn.execute("INSERT INTO sensors(sensor_id,host_id,kind,scope_key,coverage_group,method_key,source_version,counter_modulus_uwh,created_at_ms,source_id)
              VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT(sensor_id) DO UPDATE SET sensor_id=excluded.sensor_id
              WHERE (source_id,host_id,kind,scope_key,coverage_group,method_key,source_version,counter_modulus_uwh)
                 IS (excluded.source_id,excluded.host_id,excluded.kind,excluded.scope_key,excluded.coverage_group,excluded.method_key,excluded.source_version,excluded.counter_modulus_uwh)",
            params![sensor.id.to_string(),sensor.host.to_string(),kind,scope.to_string(),sensor.coverage_group.to_string(),method.to_string(),source_version.to_string(),sensor.counter_modulus_uwh,at_ms,source.to_string()])?)
    }

    pub fn store_power_sample(
        &mut self,
        sample_key: [u8; 32],
        sample: &PowerSample,
        interval_ns: Option<i64>,
    ) -> Result<(), StoreError> {
        changed(self.conn.execute(
            "INSERT INTO power_samples(sample_id,sensor_id,sample_key,clock_epoch,sampled_at_ms,monotonic_ns,interval_ns,power_mw,energy_counter_uwh,quality)
             SELECT ?1,s.sensor_id,?3,?4,?5,?6,?7,?8,?9,?10 FROM sensors s WHERE s.sensor_id=?2
                AND (?9 IS NULL OR s.counter_modulus_uwh IS NULL OR ?9<s.counter_modulus_uwh)
             ON CONFLICT(sensor_id,sample_key) DO UPDATE SET sample_key=excluded.sample_key
             WHERE (clock_epoch,sampled_at_ms,monotonic_ns,interval_ns,power_mw,energy_counter_uwh,quality)
                IS (excluded.clock_epoch,excluded.sampled_at_ms,excluded.monotonic_ns,excluded.interval_ns,excluded.power_mw,excluded.energy_counter_uwh,excluded.quality)",
            params![Uuid::new_v4().to_string(), sample.sensor.to_string(),sample_key,sample.epoch.to_string(),sample.utc_ms,
                sample.monotonic_ns,interval_ns,sample.power_mw,sample.counter_uwh,sample_quality(sample.quality)])?)
    }

    pub fn register_energy_method(
        &mut self,
        id: Uuid,
        key: Uuid,
        version: u32,
        kind: EnergyMethodKind,
    ) -> Result<(), StoreError> {
        if version == 0 {
            return Err(StoreError::Invalid);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO energy_methods(method_id,kind,method_key,version) VALUES (?1,?2,?3,?4) ON CONFLICT DO NOTHING",
            params![id.to_string(),kind.key(),key.to_string(),version.to_string()])?;
        let matches=tx.query_row("SELECT EXISTS(SELECT 1 FROM energy_methods WHERE method_id=?1 AND kind=?2 AND method_key=?3 AND version=?4)",
            params![id.to_string(),kind.key(),key.to_string(),version.to_string()],|r| r.get::<_,bool>(0))?;
        if !matches {
            return Err(StoreError::Conflict);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn store_energy_estimate(&mut self, e: &EnergyEstimate) -> Result<(), StoreError> {
        if e.revision == 0
            || (e.end_ms.is_some() && e.start_ms.is_none())
            || (e.value == EnergyValue::Unavailable && e.partial)
        {
            return Err(StoreError::Invalid);
        }
        let (kind, host, sensor, event, event_revision, scope) = match e.source {
            EnergySource::Local {
                host,
                sensor,
                scope,
            } => (
                "local",
                Some(host.to_string()),
                Some(sensor.to_string()),
                None,
                None,
                scope,
            ),
            EnergySource::Cloud { event, scope } => (
                "cloud",
                None,
                None,
                Some(event.id.to_string()),
                Some(event.revision),
                scope,
            ),
        };
        let (measured, low, high) = match e.value {
            EnergyValue::Measured(v) => (Some(v), None, None),
            EnergyValue::Range { low_uwh, high_uwh } => (None, Some(low_uwh), Some(high_uwh)),
            EnergyValue::Unavailable => (None, None, None),
        };
        let status = if e.value == EnergyValue::Unavailable {
            "unavailable"
        } else if e.partial {
            "partial"
        } else {
            "available"
        };
        changed(self.conn.execute(
            "INSERT INTO energy_estimates(energy_id,energy_key,kind,host_id,sensor_id,event_id,method_id,scope_key,start_at_ms,end_at_ms,
                measured_uwh,low_uwh,high_uwh,covered_duration_ns,requested_duration_ns,status,revision,calculated_at_ms)
             SELECT :id,:key,:kind,:host,:sensor,:event,:method,:scope,:start,:end,:measured,:low,:high,:covered,:requested,:status,:revision,:at
             WHERE (:revision=1 OR EXISTS(SELECT 1 FROM energy_estimates WHERE energy_id=:id))
               AND (:event IS NULL OR EXISTS(SELECT 1 FROM usage_events WHERE event_id=:event AND scope_id=:scope AND revision=:event_revision
                    AND (:status='unavailable' OR (quality<>'conflict' AND unresolved_overlap=0))))
             ON CONFLICT(energy_id) DO UPDATE SET start_at_ms=excluded.start_at_ms,end_at_ms=excluded.end_at_ms,measured_uwh=excluded.measured_uwh,
                low_uwh=excluded.low_uwh,high_uwh=excluded.high_uwh,covered_duration_ns=excluded.covered_duration_ns,requested_duration_ns=excluded.requested_duration_ns,
                status=excluded.status,revision=excluded.revision,calculated_at_ms=excluded.calculated_at_ms
             WHERE (energy_key,kind,host_id,sensor_id,event_id,method_id,scope_key) IS
                (excluded.energy_key,excluded.kind,excluded.host_id,excluded.sensor_id,excluded.event_id,excluded.method_id,excluded.scope_key)
               AND (excluded.revision=revision+1 OR
                 (revision,start_at_ms,end_at_ms,measured_uwh,low_uwh,high_uwh,covered_duration_ns,requested_duration_ns,status,calculated_at_ms) IS
                 (excluded.revision,excluded.start_at_ms,excluded.end_at_ms,excluded.measured_uwh,excluded.low_uwh,excluded.high_uwh,
                  excluded.covered_duration_ns,excluded.requested_duration_ns,excluded.status,excluded.calculated_at_ms))",
            named_params!{":id":e.id.to_string(),":key":e.identity,":kind":kind,":host":host,":sensor":sensor,":event":event,":method":e.method.to_string(),
                ":event_revision":event_revision,":scope":scope.to_string(),":start":e.start_ms,":end":e.end_ms,":measured":measured,":low":low,":high":high,
                ":covered":e.covered_ns,":requested":e.requested_ns,":status":status,":revision":e.revision,":at":e.calculated_at_ms})?)
    }

    /// Price and persist the entire interval or one point observation. A
    /// rate boundary, missing time, or missing energy leaves the cost unknown.
    /// One (estimate revision, calculation version) identifies one result.
    pub fn record_energy_cost(
        &mut self,
        energy_id: Uuid,
        revision: u32,
        calculation_version: u32,
        now_ms: i64,
    ) -> Result<RecordedCost, StoreError> {
        if calculation_version == 0 {
            return Err(StoreError::Invalid);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = energy_id.to_string();
        let mut stmt=tx.prepare("SELECT kind,start_at_ms,end_at_ms,COALESCE(measured_uwh,low_uwh),COALESCE(measured_uwh,high_uwh),status
            FROM energy_estimates WHERE energy_id=?1 AND revision=?2")?;
        let energy = stmt
            .query_row(params![id, revision], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })
            .optional()?
            .ok_or(StoreError::Conflict)?;
        drop(stmt);
        let version = calculation_version.to_string();
        if let Some(previous) = read_cost(&tx, &id, revision, &version)? {
            tx.commit()?;
            return Ok(previous);
        }
        let (kind, start, end, low, high, quality) = energy;
        let series = if kind == "local" {
            RateSeries::LocalBill
        } else {
            RateSeries::CloudAssumption
        };
        let cost = if let (Some(start), Some(low), Some(high)) = (start, low, high) {
            price_in_connection(&tx, series, start, end, low, high)?
        } else {
            None
        };
        let status = if cost.is_none() {
            "unavailable"
        } else if quality == "partial" {
            "partial"
        } else {
            "available"
        };
        tx.execute("INSERT INTO electricity_costs(cost_id,energy_id,energy_revision,rate_id,rate_series,segment_start_ms,segment_end_ms,currency,
              low_microcurrency,high_microcurrency,status,calculation_version,calculated_at_ms,segment_key)
            VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,'whole')",
            params![Uuid::new_v4().to_string(),id,revision,cost.as_ref().map(|c|c.rate.id.to_string()),series.key(),start,end,
                cost.as_ref().map(|c|c.rate.currency.code()),cost.as_ref().map(|c|c.low_micros),cost.as_ref().map(|c|c.high_micros),status,version,now_ms])?;
        let recorded = read_cost(&tx, &id, revision, &version)?.ok_or(StoreError::Database)?;
        tx.commit()?;
        Ok(recorded)
    }

    pub fn energy_cost(
        &self,
        energy_id: Uuid,
        revision: u32,
        calculation_version: u32,
    ) -> Result<Option<RecordedCost>, StoreError> {
        read_cost(
            &self.conn,
            &energy_id.to_string(),
            revision,
            &calculation_version.to_string(),
        )
    }
}

fn read_cost(
    conn: &Connection,
    id: &str,
    revision: u32,
    version: &str,
) -> Result<Option<RecordedCost>, StoreError> {
    let mut stmt=conn.prepare("SELECT rate_id,rate_series,currency,low_microcurrency,high_microcurrency,status,calculated_at_ms
       FROM electricity_costs WHERE energy_id=?1 AND energy_revision=?2 AND calculation_version=?3 AND segment_key='whole'")?;
    let mut rows = stmt.query(params![id, revision, version])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let rate_id = row
        .get::<_, Option<String>>(0)?
        .map(|v| Uuid::parse_str(&v).map_err(|_| StoreError::Schema))
        .transpose()?;
    let series = match row.get::<_, String>(1)?.as_str() {
        "local_bill" => RateSeries::LocalBill,
        "cloud_assumption" => RateSeries::CloudAssumption,
        _ => return Err(StoreError::Schema),
    };
    let currency = row
        .get::<_, Option<String>>(2)?
        .map(|c| Currency::from_code(&c).ok_or(StoreError::Schema))
        .transpose()?;
    Ok(Some(RecordedCost {
        rate_id,
        series,
        currency,
        low_micros: row.get(3)?,
        high_micros: row.get(4)?,
        partial: row.get::<_, String>(5)? == "partial",
        calculated_at_ms: row.get(6)?,
    }))
}
