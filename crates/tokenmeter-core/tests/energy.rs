//! S09 and S10 use synthetic counters, power and rates.
use iso_currency::Currency;
use tokenmeter_core::energy::{
    ElectricityRate, PowerSample, Quality, RateRepository, RateSeries, RateSource,
    SensorDescriptor, SensorKind, TaxTreatment, interval_uwh,
};
use tokenmeter_core::storage::{Store, StoreError};
use uuid::Uuid;

const HOUR_NS: i64 = 3_600_000_000_000;
const KWH_IN_UWH: i64 = 1_000_000_000;

fn sensor() -> SensorDescriptor {
    SensorDescriptor {
        id: Uuid::from_u128(1),
        host: Uuid::from_u128(2),
        coverage_group: Uuid::from_u128(3),
        kind: SensorKind::Gpu,
        counter_modulus_uwh: None,
    }
}

fn sample(ns: i64, mw: i64) -> PowerSample {
    PowerSample {
        sensor: sensor().id,
        epoch: Uuid::from_u128(4),
        // Wall-clock corrections do not change the monotonic integration interval.
        utc_ms: 1,
        monotonic_ns: ns,
        power_mw: Some(mw),
        counter_uwh: None,
        quality: Quality::Valid,
    }
}

#[test]
fn power_integration_uses_monotonic_elapsed_time_and_rounds_once_to_even() {
    let start = sample(0, 100_000);
    let end = sample(HOUR_NS, 100_000);
    assert_eq!(
        interval_uwh(&sensor(), &start, &end, HOUR_NS, false),
        Ok(Some(100_000_000))
    );
    // A linear ramp from 50 W to 150 W has the same trapezoidal mean.
    assert_eq!(
        interval_uwh(
            &sensor(),
            &sample(0, 50_000),
            &sample(HOUR_NS, 150_000),
            HOUR_NS,
            false
        ),
        Ok(Some(100_000_000))
    );
    for (mw, expected) in [(1, 0), (3, 2), (5, 2), (7, 4)] {
        assert_eq!(
            interval_uwh(
                &sensor(),
                &sample(0, mw),
                &sample(1_800_000_000, mw),
                HOUR_NS,
                false
            ),
            Ok(Some(expected))
        );
    }
    assert_eq!(
        interval_uwh(
            &sensor(),
            &sample(0, i64::MAX),
            &sample(i64::MAX, i64::MAX),
            i64::MAX,
            false
        ),
        Err(StoreError::Invalid)
    );
}

#[test]
fn invalid_or_unrelated_samples_cannot_fill_a_gap() {
    let start = sample(0, 100_000);
    let end = sample(HOUR_NS, 100_000);
    assert_eq!(
        interval_uwh(&sensor(), &start, &end, HOUR_NS - 1, true),
        Ok(None)
    );
    for quality in [
        Quality::Gap,
        Quality::Reset,
        Quality::PermissionDenied,
        Quality::Unsupported,
    ] {
        let interrupted = PowerSample {
            quality,
            ..end.clone()
        };
        assert_eq!(
            interval_uwh(&sensor(), &start, &interrupted, HOUR_NS, true),
            Ok(None)
        );
    }
    let next_boot = PowerSample {
        epoch: Uuid::from_u128(5),
        ..end.clone()
    };
    assert_eq!(
        interval_uwh(&sensor(), &start, &next_boot, HOUR_NS, true),
        Ok(None)
    );
    let missing = PowerSample {
        power_mw: None,
        ..end.clone()
    };
    assert_eq!(
        interval_uwh(&sensor(), &start, &missing, HOUR_NS, true),
        Ok(None)
    );
    let different_sensor = PowerSample {
        sensor: Uuid::from_u128(6),
        ..end
    };
    assert_eq!(
        interval_uwh(&sensor(), &start, &different_sensor, HOUR_NS, true),
        Err(StoreError::Invalid)
    );
}

#[test]
fn hardware_counter_has_precedence_and_rollover_requires_verified_continuity() {
    let known_modulus = SensorDescriptor {
        counter_modulus_uwh: Some(1_000),
        ..sensor()
    };
    let first = PowerSample {
        counter_uwh: Some(990),
        ..sample(0, 100_000)
    };
    let last = PowerSample {
        counter_uwh: Some(995),
        ..sample(HOUR_NS, 100_000)
    };
    assert_eq!(
        interval_uwh(&known_modulus, &first, &last, HOUR_NS, false),
        Ok(Some(5))
    );
    let wrapped = PowerSample {
        counter_uwh: Some(3),
        ..last.clone()
    };
    assert_eq!(
        interval_uwh(&known_modulus, &first, &wrapped, HOUR_NS, true),
        Ok(Some(13))
    );
    assert_eq!(
        interval_uwh(&known_modulus, &first, &wrapped, HOUR_NS, false),
        Ok(None)
    );
    assert_eq!(
        interval_uwh(&sensor(), &first, &wrapped, HOUR_NS, true),
        Ok(None)
    );
    let invalid = PowerSample {
        counter_uwh: Some(1_000),
        ..last
    };
    assert_eq!(
        interval_uwh(&known_modulus, &first, &invalid, HOUR_NS, true),
        Err(StoreError::Invalid)
    );
}

fn rate(
    id: u128,
    series: RateSeries,
    from_ms: i64,
    currency: Currency,
    micros_per_kwh: i64,
) -> ElectricityRate {
    ElectricityRate {
        id: Uuid::from_u128(id),
        series,
        from_ms,
        currency,
        micros_per_kwh,
        source: match series {
            RateSeries::LocalBill => RateSource::Bill,
            RateSeries::CloudAssumption => RateSource::Assumption,
        },
        taxes: TaxTreatment::Unknown,
    }
}

#[test]
fn rate_histories_select_independently_and_preserve_currency_and_range() {
    use RateSeries::{CloudAssumption, LocalBill};
    let mut store = Store::in_memory().unwrap();
    let local = rate(1, LocalBill, 10, Currency::USD, 150_000);
    let cloud = rate(2, CloudAssumption, 10, Currency::EUR, 80_000);
    let revised_local = rate(3, LocalBill, 100, Currency::USD, 200_000);
    for r in [&local, &cloud, &revised_local] {
        store.append_rate(r, r.from_ms).unwrap();
    }

    assert_eq!(
        store
            .price_energy(LocalBill, 9, None, KWH_IN_UWH, KWH_IN_UWH)
            .unwrap(),
        None
    );
    let priced = store
        .price_energy(LocalBill, 10, Some(100), KWH_IN_UWH, KWH_IN_UWH)
        .unwrap()
        .unwrap();
    assert_eq!(
        (priced.low_micros, priced.high_micros, priced.rate),
        (150_000, 150_000, local)
    );
    assert_eq!(
        store.price_energy(LocalBill, 99, Some(101), 1, 1).unwrap(),
        None
    );
    assert_eq!(store.rate_at(LocalBill, 100).unwrap(), Some(revised_local));
    let range = store
        .price_energy(
            CloudAssumption,
            99,
            Some(101),
            KWH_IN_UWH / 2,
            KWH_IN_UWH * 3 / 2,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        (range.low_micros, range.high_micros, range.rate),
        (40_000, 120_000, cloud)
    );
    assert!(
        store
            .append_rate(&rate(4, LocalBill, 99, Currency::USD, 1), 100)
            .is_err()
    );
    assert!(
        store
            .append_rate(&rate(5, LocalBill, 100, Currency::USD, 1), 100)
            .is_err()
    );
}

#[test]
fn cost_integer_boundaries_round_to_even_and_unknown_is_distinct_from_zero() {
    let mut store = Store::in_memory().unwrap();
    let series = RateSeries::LocalBill;
    store
        .append_rate(&rate(1, series, 0, Currency::USD, 1), 0)
        .unwrap();
    for (uwh, micros) in [
        (0, 0),
        (500_000_000, 0),
        (1_500_000_000, 2),
        (2_500_000_000, 2),
        (3_500_000_000, 4),
    ] {
        let cost = store
            .price_energy(series, 0, None, uwh, uwh)
            .unwrap()
            .unwrap();
        assert_eq!((cost.low_micros, cost.high_micros), (micros, micros));
    }
    assert_eq!(
        store.price_energy(series, 0, None, 5, 4),
        Err(StoreError::Invalid)
    );
    assert_eq!(
        store.price_energy(series, 0, None, -1, 2),
        Err(StoreError::Invalid)
    );
    assert_eq!(
        store.price_energy(series, 0, Some(0), 1, 1),
        Err(StoreError::Invalid)
    );
    store
        .append_rate(&rate(2, series, 1, Currency::USD, i64::MAX), 1)
        .unwrap();
    assert_eq!(
        store.price_energy(series, 1, None, i64::MAX, i64::MAX),
        Err(StoreError::Invalid)
    );
}
