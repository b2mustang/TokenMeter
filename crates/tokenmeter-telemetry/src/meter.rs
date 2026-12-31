//! Integrates readings into stored energy. Each stored row is one uninterrupted
//! run of samples from one sensor. Time that no row covers was not measured.
use std::collections::HashMap;
use std::time::Duration;

use tokenmeter_core::energy::records::{
    EnergyEstimate, EnergyMethodKind, EnergySource, EnergyValue,
};
use tokenmeter_core::energy::{PowerSample, Quality, SensorDescriptor, interval_uwh};
use tokenmeter_core::storage::{
    Coverage, SourceKind, SourceRegistration, Store, StoreError, scoped_identity,
};
use uuid::Uuid;

use crate::sensors::{Component, Reading};

pub const ADAPTER_VERSION: u32 = 1;
/// Rows end at quarter hours. Every current timezone offset is a multiple of
/// this, so rows line up with local hours and days.
const ROW_MS: i64 = 15 * 60 * 1000;
/// Write an open row at most this often. A crash loses no more than this.
const WRITE_EVERY_NS: i64 = 60_000_000_000;

/// Fixed identifiers of the two calculation methods, version 1.
const INTEGRATED: Uuid = Uuid::from_u128(0x5b0e_54a7_60c1_4e0c_9d57_0f5c_3b8a_1e01);
const COUNTER: Uuid = Uuid::from_u128(0x5b0e_54a7_60c1_4e0c_9d57_0f5c_3b8a_1e02);

struct Row {
    id: Uuid,
    start_ms: i64,
    end_ms: i64,
    uwh: i64,
    covered_ns: i64,
    revision: u32,
    written_ns: i64,
}

struct Tracked {
    sensor: SensorDescriptor,
    scope: Uuid,
    method: Uuid,
    previous: Option<PowerSample>,
    row: Option<Row>,
}

pub struct Meter {
    key: [u8; 32],
    source: SourceRegistration,
    max_gap_ns: i64,
    sensors: HashMap<Uuid, Tracked>,
}

impl Meter {
    /// Two samples further apart than `max_gap` are not connected.
    pub fn new(
        key: [u8; 32],
        source: SourceRegistration,
        max_gap: Duration,
    ) -> Result<Self, StoreError> {
        let max_gap_ns = i64::try_from(max_gap.as_nanos()).map_err(|_| StoreError::Invalid)?;
        if source.kind != SourceKind::SupportedApi
            || source.coverage != Coverage::Telemetry
            || source.adapter_version != ADAPTER_VERSION
            || max_gap_ns == 0
        {
            return Err(StoreError::Invalid);
        }
        Ok(Self {
            key,
            source,
            max_gap_ns,
            sensors: HashMap::new(),
        })
    }

    /// Add one set of readings. Collection consent is checked before any write.
    pub fn record(&mut self, store: &mut Store, readings: &[Reading]) -> Result<(), StoreError> {
        store.require_source(&self.source)?;
        for reading in readings {
            // A sensor that cannot be read has no energy to record.
            let readable = !matches!(
                reading.sample.quality,
                Quality::PermissionDenied | Quality::Unsupported
            );
            if readable && !self.sensors.contains_key(&reading.sensor.id) {
                self.register(store, reading)?;
            }
        }
        let ids: Vec<Uuid> = self.sensors.keys().copied().collect();
        for id in ids {
            let sample = readings
                .iter()
                .find(|r| r.sensor.id == id)
                .map(|r| &r.sample);
            self.advance(store, id, sample)?;
        }
        Ok(())
    }

    fn register(&mut self, store: &mut Store, reading: &Reading) -> Result<(), StoreError> {
        let (method, kind) = match reading.component {
            Component::CpuPackage => (COUNTER, EnergyMethodKind::LocalCounter),
            Component::NvidiaBoard | Component::AmdGpuSoc => {
                (INTEGRATED, EnergyMethodKind::LocalIntegrated)
            }
        };
        store.register_energy_method(method, method, 1, kind)?;
        store.register_sensor(
            self.source.id,
            &reading.sensor,
            reading.scope,
            method,
            ADAPTER_VERSION,
            reading.sample.utc_ms,
        )?;
        self.sensors.insert(
            reading.sensor.id,
            Tracked {
                sensor: reading.sensor.clone(),
                scope: reading.scope,
                method,
                previous: None,
                row: None,
            },
        );
        Ok(())
    }

    fn advance(
        &mut self,
        store: &mut Store,
        id: Uuid,
        sample: Option<&PowerSample>,
    ) -> Result<(), StoreError> {
        let Some(tracked) = self.sensors.get_mut(&id) else {
            return Ok(());
        };
        let previous = tracked.previous.take();
        let interval = match (&previous, sample) {
            // The rollover of a counter cannot be told from a reset here.
            (Some(a), Some(b)) => interval_uwh(&tracked.sensor, a, b, self.max_gap_ns, false)?
                .map(|uwh| (a.utc_ms, b, uwh, b.monotonic_ns - a.monotonic_ns)),
            _ => None,
        };
        tracked.previous = sample.filter(|s| s.quality == Quality::Valid).cloned();
        // A clock correction within an epoch can leave no wall time to store.
        let interval = interval.filter(|(start, end, ..)| end.utc_ms > *start);
        let Some((start_ms, end, uwh, elapsed)) = interval else {
            return self.close(store, id);
        };
        let row = tracked.row.get_or_insert_with(|| Row {
            id: Uuid::new_v4(),
            start_ms,
            end_ms: start_ms,
            uwh: 0,
            covered_ns: 0,
            revision: 0,
            written_ns: 0,
        });
        row.uwh = row.uwh.checked_add(uwh).ok_or(StoreError::Invalid)?;
        row.covered_ns += elapsed;
        row.end_ms = end.utc_ms;
        if row.start_ms.div_euclid(ROW_MS) != row.end_ms.div_euclid(ROW_MS) {
            return self.close(store, id);
        }
        if row.revision == 0 || row.covered_ns - row.written_ns >= WRITE_EVERY_NS {
            self.write(store, id)?;
        }
        Ok(())
    }

    fn write(&mut self, store: &mut Store, id: Uuid) -> Result<(), StoreError> {
        let Some(tracked) = self.sensors.get_mut(&id) else {
            return Ok(());
        };
        let Some(row) = &mut tracked.row else {
            return Ok(());
        };
        if row.revision > 0 && row.written_ns == row.covered_ns {
            return Ok(());
        }
        let revision = row.revision + 1;
        store.store_energy_estimate(&EnergyEstimate {
            id: row.id,
            identity: scoped_identity(
                &self.key,
                self.source.id,
                &[b"energy-row-v1", row.id.as_bytes()],
            ),
            method: tracked.method,
            source: EnergySource::Local {
                host: self.source.host,
                sensor: id,
                scope: tracked.scope,
            },
            start_ms: Some(row.start_ms),
            end_ms: Some(row.end_ms),
            value: EnergyValue::Measured(row.uwh),
            partial: false,
            covered_ns: Some(row.covered_ns),
            requested_ns: Some(row.covered_ns),
            revision,
            calculated_at_ms: row.end_ms,
        })?;
        row.revision = revision;
        row.written_ns = row.covered_ns;
        Ok(())
    }

    fn close(&mut self, store: &mut Store, id: Uuid) -> Result<(), StoreError> {
        self.write(store, id)?;
        if let Some(tracked) = self.sensors.get_mut(&id) {
            tracked.row = None;
        }
        Ok(())
    }

    /// Write and end every open row. Call this before pausing or stopping, and
    /// when a rate changes, so that a row never spans two prices.
    pub fn flush(&mut self, store: &mut Store) -> Result<(), StoreError> {
        let ids: Vec<Uuid> = self.sensors.keys().copied().collect();
        for id in ids {
            self.close(store, id)?;
            if let Some(tracked) = self.sensors.get_mut(&id) {
                tracked.previous = None;
            }
        }
        Ok(())
    }
}
