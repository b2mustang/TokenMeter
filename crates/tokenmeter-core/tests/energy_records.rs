//! Scoped synthetic measurements, versioned energy, and stored historical cost.
use iso_currency::Currency;
use tokenmeter_core::energy::records::*;
use tokenmeter_core::energy::*;
use tokenmeter_core::storage::*;
use uuid::Uuid;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn sensor(store: &mut Store) -> SensorDescriptor {
    store
        .register_source(&SourceRegistration {
            id: id(1),
            host: id(2),
            scope: id(3),
            provider: Provider::Ollama,
            kind: SourceKind::SupportedApi,
            scope_kind: ScopeKind::LocalRuntime,
            coverage: Coverage::Telemetry,
            consented_at_ms: 0,
            adapter_version: 1,
        })
        .unwrap();
    let sensor = SensorDescriptor {
        id: id(4),
        host: id(2),
        kind: SensorKind::Gpu,
        coverage_group: id(5),
        counter_modulus_uwh: Some(2048),
    };
    store
        .register_sensor(id(1), &sensor, id(6), id(7), 1, 0)
        .unwrap();
    sensor
}

fn estimate(store: &mut Store) -> EnergyEstimate {
    let sensor = sensor(store);
    store
        .register_energy_method(id(10), id(11), 1, EnergyMethodKind::LocalIntegrated)
        .unwrap();
    EnergyEstimate {
        id: id(12),
        identity: [12; 32],
        method: id(10),
        source: EnergySource::Local {
            host: sensor.host,
            sensor: sensor.id,
            scope: id(6),
        },
        start_ms: Some(0),
        end_ms: Some(3_600_000),
        value: EnergyValue::Measured(100_000_000),
        partial: false,
        covered_ns: Some(3_600_000_000_000),
        requested_ns: Some(3_600_000_000_000),
        revision: 1,
        calculated_at_ms: 3_600_001,
    }
}

fn rate() -> ElectricityRate {
    ElectricityRate {
        id: id(20),
        series: RateSeries::LocalBill,
        from_ms: 0,
        currency: Currency::USD,
        micros_per_kwh: 150_000,
        source: RateSource::Bill,
        taxes: TaxTreatment::Unknown,
    }
}

#[test]
fn power_sample_replay_matches_only_the_same_measurement_on_the_same_sensor() {
    let mut store = Store::in_memory().unwrap();
    let sensor = sensor(&mut store);
    store
        .register_sensor(id(1), &sensor, id(6), id(7), 1, 1)
        .unwrap();
    assert!(
        store
            .register_sensor(id(1), &sensor, id(77), id(7), 1, 1)
            .is_err()
    );
    assert!(
        store
            .register_sensor(id(55), &sensor, id(6), id(7), 1, 1)
            .is_err()
    );
    let sample = PowerSample {
        sensor: sensor.id,
        epoch: id(8),
        utc_ms: 0,
        monotonic_ns: 0,
        power_mw: Some(100_000),
        counter_uwh: Some(9),
        quality: Quality::Valid,
    };
    for _ in 0..2 {
        store.store_power_sample([1; 32], &sample, None).unwrap();
    }
    for bad in [
        PowerSample {
            power_mw: Some(0),
            ..sample.clone()
        },
        PowerSample {
            sensor: id(55),
            ..sample.clone()
        },
        PowerSample {
            quality: Quality::Unsupported,
            ..sample.clone()
        },
        PowerSample {
            counter_uwh: Some(2048),
            ..sample.clone()
        },
    ] {
        assert!(store.store_power_sample([1; 32], &bad, None).is_err());
    }
    let missing = PowerSample {
        quality: Quality::Unsupported,
        power_mw: None,
        counter_uwh: None,
        ..sample
    };
    store.store_power_sample([2; 32], &missing, None).unwrap();
    store.set_source_consent(id(1), id(3), None).unwrap();
    assert!(store.store_power_sample([3; 32], &missing, None).is_err());
    store.set_source_consent(id(1), id(3), Some(8)).unwrap();
    store.store_power_sample([3; 32], &missing, None).unwrap();
}

#[test]
fn cost_records_reopen_with_rate_currency_provenance_and_immutable_versions() {
    let path = std::env::temp_dir().join(format!(
        "tokenmeter-synthetic-energy-{}.sqlite",
        Uuid::new_v4()
    ));
    let mut store = Store::open(&path).unwrap();
    let estimate = estimate(&mut store);
    store.append_rate(&rate(), 0).unwrap();
    store.store_energy_estimate(&estimate).unwrap();
    store.store_energy_estimate(&estimate).unwrap();
    let first = store
        .record_energy_cost(estimate.id, 1, 1, 3_600_001)
        .unwrap();
    assert_eq!(first.rate_id, Some(rate().id));
    assert_eq!(first.currency, Some(Currency::USD));
    assert_eq!(first.series, RateSeries::LocalBill);
    assert_eq!(
        (first.low_micros, first.high_micros),
        (Some(15_000), Some(15_000))
    );
    assert_eq!(
        store
            .record_energy_cost(estimate.id, 1, 1, 3_600_004)
            .unwrap(),
        first
    );
    let changed = EnergyEstimate {
        value: EnergyValue::Measured(200_000_000),
        ..estimate.clone()
    };
    assert!(store.store_energy_estimate(&changed).is_err());
    store
        .store_energy_estimate(&EnergyEstimate {
            revision: 2,
            partial: true,
            ..changed
        })
        .unwrap();
    assert!(
        store
            .record_energy_cost(estimate.id, 1, 2, 3_600_002)
            .is_err()
    );
    let second = store
        .record_energy_cost(estimate.id, 2, 1, 3_600_003)
        .unwrap();
    assert!(second.partial);
    assert_eq!(second.low_micros, Some(30_000));
    drop(store);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(
        reopened.energy_cost(estimate.id, 1, 1).unwrap(),
        Some(first)
    );
    assert_eq!(
        reopened.energy_cost(estimate.id, 2, 1).unwrap(),
        Some(second)
    );
    drop(reopened);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn invalid_scope_and_version_fail_and_a_rate_boundary_has_no_fabricated_price() {
    let mut store = Store::in_memory().unwrap();
    let e = estimate(&mut store);
    store
        .register_energy_method(id(30), id(31), 1, EnergyMethodKind::CloudResearch)
        .unwrap();
    for invalid in [
        EnergyEstimate {
            source: EnergySource::Local {
                host: id(2),
                sensor: id(4),
                scope: id(999),
            },
            ..e.clone()
        },
        EnergyEstimate {
            method: id(30),
            ..e.clone()
        },
        EnergyEstimate {
            revision: 3,
            ..e.clone()
        },
        EnergyEstimate {
            value: EnergyValue::Range {
                low_uwh: 3,
                high_uwh: 2,
            },
            ..e.clone()
        },
    ] {
        assert!(store.store_energy_estimate(&invalid).is_err());
    }
    store.store_energy_estimate(&e).unwrap();
    let missing = store.record_energy_cost(e.id, 1, 1, 12).unwrap();
    assert_eq!(missing.low_micros, None);
    assert_eq!(missing.currency, None);
    store.append_rate(&rate(), 0).unwrap();
    store
        .append_rate(
            &ElectricityRate {
                id: id(21),
                from_ms: 100,
                ..rate()
            },
            100,
        )
        .unwrap();
    let boundary = store.record_energy_cost(e.id, 1, 2, 101).unwrap();
    assert_eq!(
        (boundary.rate_id, boundary.low_micros, boundary.high_micros),
        (None, None, None)
    );
    assert_eq!(store.energy_cost(e.id, 1, 1).unwrap(), Some(missing));
}
