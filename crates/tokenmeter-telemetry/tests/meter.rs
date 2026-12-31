//! Synthetic power readings through integration, storage and pricing.
use std::time::Duration;

use tokenmeter_core::energy::{
    ElectricityRate, PowerSample, Quality, RateRepository, RateSeries, RateSource,
    SensorDescriptor, SensorKind, TaxTreatment,
};
use tokenmeter_core::storage::{
    Coverage, Provider, ScopeKind, SourceKind, SourceRegistration, Store, StoreError,
};
use tokenmeter_telemetry::{ADAPTER_VERSION, Component, Meter, Reading, Telemetry};
use uuid::Uuid;

const SECOND_NS: i64 = 1_000_000_000;
const HOUR_MS: i64 = 3_600_000;
const HOST: Uuid = Uuid::from_u128(3);
const EPOCH: Uuid = Uuid::from_u128(4);

fn source() -> SourceRegistration {
    SourceRegistration {
        id: Uuid::from_u128(1),
        scope: Uuid::from_u128(2),
        host: HOST,
        provider: Provider::Ollama,
        scope_kind: ScopeKind::LocalRuntime,
        kind: SourceKind::SupportedApi,
        coverage: Coverage::Telemetry,
        consented_at_ms: 0,
        adapter_version: ADAPTER_VERSION,
    }
}

fn setup() -> (Store, Meter) {
    let mut store = Store::in_memory().unwrap();
    store.register_source(&source()).unwrap();
    let meter = Meter::new([7; 32], source(), Duration::from_secs(30)).unwrap();
    (store, meter)
}

fn reading(component: Component, second: i64, power_mw: Option<i64>) -> Reading {
    let id = Uuid::from_u128(10 + component as u128);
    Reading {
        component,
        scope: Uuid::from_u128(20 + component as u128),
        sensor: SensorDescriptor {
            id,
            host: HOST,
            coverage_group: Uuid::from_u128(30),
            kind: component.kind(),
            counter_modulus_uwh: None,
        },
        sample: PowerSample {
            sensor: id,
            epoch: EPOCH,
            utc_ms: second * 1000,
            monotonic_ns: second * SECOND_NS,
            power_mw,
            counter_uwh: None,
            quality: if power_mw.is_some() {
                Quality::Valid
            } else {
                Quality::Unsupported
            },
        },
    }
}

fn gpu(second: i64, power_mw: i64) -> Reading {
    reading(Component::NvidiaBoard, second, Some(power_mw))
}

fn rate(from_ms: i64, micros_per_kwh: i64, series: RateSeries) -> ElectricityRate {
    ElectricityRate {
        id: Uuid::new_v4(),
        series,
        from_ms,
        currency: "USD".parse().unwrap(),
        micros_per_kwh,
        source: match series {
            RateSeries::LocalBill => RateSource::Bill,
            RateSeries::CloudAssumption => RateSource::Assumption,
        },
        taxes: TaxTreatment::Unknown,
    }
}

#[test]
fn one_hundred_watts_for_an_hour_is_a_tenth_of_a_kilowatt_hour() {
    let (mut store, mut meter) = setup();
    store
        .append_rate(&rate(0, 150_000, RateSeries::LocalBill), 0)
        .unwrap();
    for second in (0..=3600).step_by(10) {
        meter.record(&mut store, &[gpu(second, 100_000)]).unwrap();
    }
    meter.flush(&mut store).unwrap();
    let total = store.energy_breakdown(HOST, &[0, 2 * HOUR_MS]).unwrap();
    assert_eq!(total.len(), 1);
    let group = &total[0];
    assert_eq!(
        (group.kind.as_str(), group.covered_ns),
        ("gpu", 3600 * SECOND_NS)
    );
    // Each 10-second interval rounds to a whole microwatt-hour.
    assert!((group.uwh - 100_000_000).abs() <= 180, "{}", group.uwh);
    let (currency, micros) = group.costs[0];
    assert_eq!(currency.code(), "USD");
    assert!((micros - 15_000).abs() <= 4, "{micros}");
    assert_eq!(group.unpriced_uwh, 0);

    // A cloud assumption leaves the local result alone.
    store
        .append_rate(&rate(0, 80_000, RateSeries::CloudAssumption), 0)
        .unwrap();
    assert_eq!(
        store.energy_breakdown(HOST, &[0, 2 * HOUR_MS]).unwrap(),
        total
    );

    // Rows end at quarter hours, so narrower buckets split the same energy.
    let quarters: Vec<i64> = (0..=4).map(|q| q * HOUR_MS / 4).collect();
    let parts = store.energy_breakdown(HOST, &quarters).unwrap();
    assert_eq!(parts.len(), 4);
    assert_eq!(parts.iter().map(|g| g.uwh).sum::<i64>(), group.uwh);
    assert!(parts.iter().all(|g| g.covered_ns == 900 * SECOND_NS));
}

#[test]
fn gaps_sleep_and_unreadable_samples_are_missing_time() {
    let (mut store, mut meter) = setup();
    let mut after_sleep = [gpu(4000, 100_000), gpu(4010, 100_000)];
    for reading in &mut after_sleep {
        reading.sample.epoch = Uuid::from_u128(5);
    }
    let missing = reading(Component::NvidiaBoard, 230, None);
    let steps: Vec<Vec<Reading>> = vec![
        vec![gpu(0, 100_000)],
        vec![gpu(10, 100_000)],
        // More than 30 seconds without a sample.
        vec![gpu(200, 100_000)],
        vec![gpu(210, 100_000)],
        // The sensor stops answering, and then disappears.
        vec![missing],
        vec![gpu(240, 100_000)],
        vec![gpu(250, 100_000)],
        vec![],
        vec![gpu(260, 100_000)],
        vec![after_sleep[0].clone()],
        vec![after_sleep[1].clone()],
    ];
    for readings in &steps {
        meter.record(&mut store, readings).unwrap();
    }
    meter.flush(&mut store).unwrap();
    let total = store.energy_breakdown(HOST, &[0, 2 * HOUR_MS]).unwrap();
    // Four measured intervals of 10 seconds at 100 W.
    assert_eq!(total[0].covered_ns, 40 * SECOND_NS);
    assert_eq!(total[0].uwh, 4 * 277_778);
    assert_eq!(
        (total[0].costs.len(), total[0].unpriced_uwh),
        (0, total[0].uwh)
    );
}

#[test]
fn counters_use_differences_and_a_decrease_is_a_gap() {
    let (mut store, mut meter) = setup();
    let cpu = |second, counter| {
        let mut r = reading(Component::CpuPackage, second, Some(0));
        r.sample.power_mw = None;
        r.sample.counter_uwh = Some(counter);
        r.sensor.counter_modulus_uwh = Some(10_000);
        r
    };
    for (second, counter) in [(0, 9_000), (10, 9_500), (20, 100), (30, 400)] {
        meter.record(&mut store, &[cpu(second, counter)]).unwrap();
    }
    meter.flush(&mut store).unwrap();
    let total = store.energy_breakdown(HOST, &[0, HOUR_MS]).unwrap();
    assert_eq!((total[0].uwh, total[0].covered_ns), (800, 20 * SECOND_NS));
    assert_eq!(total[0].kind, "cpu");
}

#[test]
fn overlapping_sensors_stay_separate_and_share_a_group() {
    let (mut store, mut meter) = setup();
    for second in [0, 10] {
        let readings = [
            reading(Component::CpuPackage, second, Some(50_000)),
            reading(Component::AmdGpuSoc, second, Some(60_000)),
        ];
        meter.record(&mut store, &readings).unwrap();
    }
    meter.flush(&mut store).unwrap();
    let total = store.energy_breakdown(HOST, &[0, HOUR_MS]).unwrap();
    assert_eq!(total.len(), 2);
    assert_ne!(total[0].sensor, total[1].sensor);
    assert_eq!(total[0].coverage_group, total[1].coverage_group);
}

#[test]
fn a_rate_change_prices_each_side_at_its_own_rate() {
    let (mut store, mut meter) = setup();
    let local = RateSeries::LocalBill;
    store.append_rate(&rate(0, 100_000, local), 0).unwrap();
    for second in (0..=60).step_by(10) {
        meter.record(&mut store, &[gpu(second, 360_000)]).unwrap();
    }
    meter.flush(&mut store).unwrap();
    store.append_rate(&rate(60_000, 200_000, local), 0).unwrap();
    for second in (60..=120).step_by(10) {
        meter.record(&mut store, &[gpu(second, 360_000)]).unwrap();
    }
    meter.flush(&mut store).unwrap();
    // 360 W for one minute is 6 Wh: 600 and then 1,200 millionths.
    let total = store.energy_breakdown(HOST, &[0, HOUR_MS]).unwrap();
    assert_eq!((total[0].uwh, total[0].unpriced_uwh), (12_000_000, 0));
    assert_eq!(total[0].costs[0].1, 1_800);
    // Separate periods add up in the same way, and leave out the time between.
    let parts = |periods: &[(i64, i64)]| store.energy_in_periods(HOST, periods).unwrap();
    assert_eq!(parts(&[(0, 60_000), (60_000, HOUR_MS)]), total);
    let first = parts(&[(0, 60_000), (HOUR_MS, 2 * HOUR_MS)]);
    assert_eq!((first[0].uwh, first[0].costs[0].1), (6_000_000, 600));
    assert_eq!(parts(&[]), []);

    // Deleting one computer's energy leaves another's, and the rates.
    assert_eq!(store.delete_energy_history(Uuid::from_u128(99)), Ok(0));
    assert_eq!(store.energy_breakdown(HOST, &[0, HOUR_MS]).unwrap(), total);
    assert_eq!(store.delete_energy_history(HOST), Ok(2));
    assert!(
        store
            .energy_breakdown(HOST, &[0, HOUR_MS])
            .unwrap()
            .is_empty()
    );
    assert!(store.rate_at(local, 60_000).unwrap().is_some());
    // The next readings are recorded as usual.
    for second in [130, 140] {
        meter.record(&mut store, &[gpu(second, 360_000)]).unwrap();
    }
    meter.flush(&mut store).unwrap();
    assert_eq!(
        store.energy_breakdown(HOST, &[0, HOUR_MS]).unwrap()[0].uwh,
        1_000_000
    );
}

#[test]
fn revoked_consent_stops_recording_and_readings_survive_a_long_open_row() {
    let (mut store, mut meter) = setup();
    for second in (0..=300).step_by(10) {
        meter.record(&mut store, &[gpu(second, 100_000)]).unwrap();
    }
    // Written within the last minute even though the row is still open.
    let total = store.energy_breakdown(HOST, &[0, HOUR_MS]).unwrap();
    assert!(total[0].covered_ns >= 240 * SECOND_NS);
    let s = source();
    store.set_source_consent(s.id, s.scope, None).unwrap();
    let denied = meter.record(&mut store, &[gpu(310, 100_000)]);
    assert_eq!(denied, Err(StoreError::Invalid));

    let mut wrong = source();
    wrong.kind = SourceKind::Log;
    assert!(Meter::new([7; 32], wrong, Duration::from_secs(30)).is_err());
}

#[test]
#[ignore = "reads real power sensors of this computer; run it by hand"]
fn live_sensors_of_this_computer() {
    let mut telemetry = Telemetry::new([7; 32], HOST);
    let (mut store, mut meter) = setup();
    for _ in 0..4 {
        let readings = telemetry.read();
        for r in &readings {
            let kind = matches!(r.sensor.kind, SensorKind::Gpu);
            let s = &r.sample;
            println!(
                "{} gpu={kind} {:?} power_mw={:?} counter={}",
                r.component.key(),
                s.quality,
                s.power_mw,
                s.counter_uwh.is_some()
            );
        }
        meter.record(&mut store, &readings).unwrap();
        std::thread::sleep(Duration::from_secs(2));
    }
    meter.flush(&mut store).unwrap();
    for g in store.energy_breakdown(HOST, &[0, i64::MAX]).unwrap() {
        println!(
            "{} {} uWh over {} ms",
            g.kind,
            g.uwh,
            g.covered_ns / 1_000_000
        );
    }
}
