//! S07. Synthetic observations only. Times are UTC milliseconds.
use tokenmeter_core::quota::*;
use tokenmeter_core::storage::{
    Coverage, Provider, ScopeKind, SourceKind, SourceRegistration, Store, StoreError,
};
use uuid::Uuid;

fn source(
    store: &mut Store,
    id: u128,
    scope: u128,
    kind: SourceKind,
    scope_kind: ScopeKind,
) -> SourceRegistration {
    let registration = SourceRegistration {
        id: Uuid::from_u128(id),
        host: Uuid::from_u128(80),
        scope: Uuid::from_u128(scope),
        provider: Provider::ClaudeCode,
        scope_kind,
        kind,
        coverage: Coverage::Quota,
        consented_at_ms: 0,
        adapter_version: 1,
    };
    store.register_source(&registration).unwrap();
    registration
}

fn percent(source: &SourceRegistration, window: &str) -> QuotaSnapshot {
    QuotaSnapshot {
        query: QuotaQuery {
            source: source.id,
            scope: source.scope,
            metric: QuotaKey::new("subscription").unwrap(),
            window: QuotaKey::new(window).unwrap(),
            model: None,
        },
        identity: [1; 32],
        unit: QuotaUnit::Percent,
        scale: 4,
        used: Some(642_500),
        total: None,
        remaining: None,
        duration_ms: None,
        window_start_ms: None,
        reset_at_ms: None,
        received_at_ms: 10,
        provider_measured_at_ms: None,
        fresh_until_ms: Some(30),
        availability: Availability::Available,
        attribution: Attribution::Verified,
    }
}

fn latest(store: &Store, snapshot: &QuotaSnapshot, now: i64) -> QuotaView {
    store.latest_quota(&snapshot.query, now).unwrap().unwrap()
}

fn unavailable(previous: &QuotaSnapshot, identity: u8, receipt: i64) -> QuotaSnapshot {
    QuotaSnapshot {
        identity: [identity; 32],
        availability: Availability::Unavailable,
        used: None,
        total: None,
        remaining: None,
        received_at_ms: receipt,
        provider_measured_at_ms: None,
        ..previous.clone()
    }
}

#[test]
fn later_failure_preserves_separate_reading_and_recovery_cannot_renew_cached_values() {
    let mut store = Store::in_memory().unwrap();
    let registration = source(
        &mut store,
        1,
        11,
        SourceKind::Statusline,
        ScopeKind::VerifiedAccount,
    );
    let first = QuotaSnapshot {
        provider_measured_at_ms: Some(8),
        reset_at_ms: Some(90),
        ..percent(&registration, "five_hour")
    };
    store.store_quota(&first).unwrap();
    let failure = unavailable(&first, 2, 20);
    store.store_quota(&failure).unwrap();
    store
        .store_quota(&QuotaSnapshot {
            received_at_ms: 25,
            ..failure.clone()
        })
        .unwrap();
    let failed = latest(&store, &failure, 25);
    assert!(failed.stale);
    assert!(!failed.is_verified_live());
    assert_eq!(
        (
            failed.availability,
            failed.used,
            failed.received_at_ms,
            failed.last_distinct_at_ms,
            failed.provider_measured_at_ms
        ),
        (Availability::Unavailable, None, 25, 20, None)
    );
    let previous = failed.last_known.expect("separate reading with provenance");
    assert_eq!(
        (
            previous.availability,
            previous.used,
            previous.received_at_ms,
            previous.last_distinct_at_ms,
            previous.provider_measured_at_ms,
            previous.reset_at_ms
        ),
        (
            Availability::Available,
            Some(642500),
            10,
            10,
            Some(8),
            Some(90)
        )
    );
    assert_eq!(
        store.store_quota(&QuotaSnapshot {
            identity: [3; 32],
            received_at_ms: 40,
            provider_measured_at_ms: Some(5),
            ..first.clone()
        }),
        Err(StoreError::Conflict)
    );
    let recovered = QuotaSnapshot {
        identity: [4; 32],
        received_at_ms: 41,
        fresh_until_ms: Some(80),
        ..first
    };
    store.store_quota(&recovered).unwrap();
    let cached = latest(&store, &recovered, 41);
    assert_eq!(
        (cached.availability, cached.used, cached.last_distinct_at_ms),
        (Availability::Available, Some(642500), 10)
    );
    assert!(cached.stale);
    assert!(cached.last_known.is_none());
    let new_measurement = QuotaSnapshot {
        identity: [5; 32],
        received_at_ms: 42,
        provider_measured_at_ms: Some(40),
        ..recovered
    };
    store.store_quota(&new_measurement).unwrap();
    assert!(latest(&store, &new_measurement, 42).is_verified_live());
}

#[test]
fn failures_do_not_borrow_across_attribution_units_periods_sources_or_windows() {
    let mut store = Store::in_memory().unwrap();
    let registration = source(
        &mut store,
        1,
        11,
        SourceKind::SupportedApi,
        ScopeKind::VerifiedAccount,
    );
    let first = QuotaSnapshot {
        reset_at_ms: Some(30),
        ..percent(&registration, "five_hour")
    };
    store.store_quota(&first).unwrap();
    let mut failed = unavailable(&first, 2, 20);
    failed.attribution = Attribution::Unknown;
    store.store_quota(&failed).unwrap();
    assert!(latest(&store, &failed, 20).last_known.is_none());
    failed.identity = [3; 32];
    failed.received_at_ms = 21;
    failed.attribution = Attribution::Verified;
    store.store_quota(&failed).unwrap();
    assert!(latest(&store, &failed, 21).last_known.is_none());
    let new = QuotaSnapshot {
        identity: [4; 32],
        received_at_ms: 22,
        ..first
    };
    store.store_quota(&new).unwrap();
    for failure in [
        QuotaSnapshot {
            unit: QuotaUnit::Requests,
            scale: 0,
            ..unavailable(&new, 5, 25)
        },
        QuotaSnapshot {
            reset_at_ms: Some(99),
            ..unavailable(&new, 6, 26)
        },
        QuotaSnapshot {
            query: QuotaQuery {
                window: QuotaKey::new("seven_day").unwrap(),
                ..new.query.clone()
            },
            ..unavailable(&new, 7, 27)
        },
    ] {
        store.store_quota(&failure).unwrap();
        assert!(latest(&store, &failure, 29).last_known.is_none());
    }
    let other = source(
        &mut store,
        2,
        12,
        SourceKind::SupportedApi,
        ScopeKind::VerifiedAccount,
    );
    let separate = unavailable(&percent(&other, "five_hour"), 8, 30);
    store.store_quota(&separate).unwrap();
    assert!(latest(&store, &separate, 30).last_known.is_none());
}

#[test]
fn windows_and_scopes_are_independent_and_unknown_reset_is_preserved() {
    let mut store = Store::in_memory().unwrap();
    let registration = source(
        &mut store,
        1,
        11,
        SourceKind::Statusline,
        ScopeKind::VerifiedAccount,
    );
    let five = percent(&registration, "five_hour");
    let mut week = percent(&registration, "seven_day");
    week.used = Some(0);
    week.reset_at_ms = Some(21);
    store.store_quota(&five).unwrap();
    store.store_quota(&week).unwrap();
    assert_eq!(latest(&store, &five, 20).used, Some(642_500));
    assert_eq!(latest(&store, &five, 20).scale, 4);
    assert_eq!(latest(&store, &five, 20).remaining, None);
    assert_eq!(latest(&store, &five, 20).reset_at_ms, None);
    assert_eq!(latest(&store, &week, 20).used, Some(0));
    assert!(!latest(&store, &week, 20).stale);
    assert!(latest(&store, &week, 21).stale);
    assert!(!latest(&store, &five, 21).stale);
    let second = source(
        &mut store,
        2,
        12,
        SourceKind::Statusline,
        ScopeKind::VerifiedAccount,
    );
    let other = percent(&second, "five_hour");
    assert!(store.latest_quota(&other.query, 20).unwrap().is_none());
}

#[test]
fn window_batch_rolls_back_on_later_invalid_row_and_retries_atomically() {
    let mut store = Store::in_memory().unwrap();
    let registration = source(
        &mut store,
        1,
        11,
        SourceKind::Statusline,
        ScopeKind::VerifiedAccount,
    );
    let five = percent(&registration, "five_hour");
    let week = percent(&registration, "seven_day");
    let invalid = QuotaSnapshot {
        used: Some(-1),
        ..week.clone()
    };
    assert_eq!(
        store.store_quotas(&[five.clone(), invalid]),
        Err(StoreError::Invalid)
    );
    assert!(store.latest_quota(&five.query, 15).unwrap().is_none());
    assert!(store.latest_quota(&week.query, 15).unwrap().is_none());
    assert_eq!(
        store.store_quotas(&vec![five.clone(); 1025]),
        Err(StoreError::Invalid)
    );
    assert_eq!(store.store_quotas(&[]), Ok(()));
    store.store_quotas(&[five.clone(), week.clone()]).unwrap();
    assert_eq!(latest(&store, &five, 15).used, five.used);
    assert_eq!(latest(&store, &week, 15).used, week.used);
    let replay = QuotaSnapshot {
        received_at_ms: 20,
        ..five.clone()
    };
    let conflicting = QuotaSnapshot {
        used: Some(0),
        received_at_ms: 20,
        ..week
    };
    assert_eq!(
        store.store_quotas(&[replay, conflicting]),
        Err(StoreError::Conflict)
    );
    assert_eq!(latest(&store, &five, 20).received_at_ms, 10);
}

#[test]
fn repeat_callbacks_cannot_renew_freshness_or_undo_later_changes() {
    let mut store = Store::in_memory().unwrap();
    let registration = source(
        &mut store,
        1,
        11,
        SourceKind::Statusline,
        ScopeKind::VerifiedAccount,
    );
    let first = percent(&registration, "five_hour");
    store.store_quota(&first).unwrap();
    for (id, receipt) in [(1, 20), (2, 25)] {
        let repeat = QuotaSnapshot {
            identity: [id; 32],
            received_at_ms: receipt,
            fresh_until_ms: Some(90),
            ..first.clone()
        };
        store.store_quota(&repeat).unwrap();
        let view = latest(&store, &repeat, 35);
        assert_eq!(view.received_at_ms, receipt);
        assert_eq!(view.last_distinct_at_ms, 10);
        assert_eq!(view.provider_measured_at_ms, None);
        assert!(view.stale);
    }
    let next = QuotaSnapshot {
        identity: [3; 32],
        used: Some(700_000),
        received_at_ms: 40,
        fresh_until_ms: Some(50),
        ..first.clone()
    };
    store.store_quota(&next).unwrap();
    store
        .store_quota(&QuotaSnapshot {
            received_at_ms: 45,
            ..first.clone()
        })
        .unwrap();
    let view = latest(&store, &first, 45);
    assert_eq!(view.used, Some(700_000));
    assert_eq!(view.last_distinct_at_ms, 40);
    assert_eq!(view.received_at_ms, 40);
    assert!(view.is_verified_live());
    assert!(latest(&store, &first, 51).stale);
}

#[test]
fn manual_and_unknown_attribution_never_satisfy_verified_live() {
    let mut store = Store::in_memory().unwrap();
    let auto = source(
        &mut store,
        1,
        11,
        SourceKind::Statusline,
        ScopeKind::VerifiedAccount,
    );
    let manual = source(
        &mut store,
        2,
        11,
        SourceKind::Manual,
        ScopeKind::VerifiedAccount,
    );
    let uncertain = source(
        &mut store,
        3,
        13,
        SourceKind::Statusline,
        ScopeKind::UnknownIsolated,
    );
    let automatic = percent(&auto, "rolling");
    let manual = percent(&manual, "rolling");
    store.store_quota(&manual).unwrap();
    assert!(latest(&store, &manual, 20).manual);
    assert!(!latest(&store, &manual, 20).is_verified_live());
    assert!(store.latest_quota(&automatic.query, 20).unwrap().is_none());
    let mut uncertain = percent(&uncertain, "rolling");
    assert_eq!(store.store_quota(&uncertain), Err(StoreError::Invalid));
    uncertain.attribution = Attribution::Unknown;
    store.store_quota(&uncertain).unwrap();
    assert!(!latest(&store, &uncertain, 20).is_verified_live());
    uncertain.identity = [2; 32];
    uncertain.received_at_ms = 21;
    uncertain.availability = Availability::Unavailable;
    uncertain.used = None;
    store.store_quota(&uncertain).unwrap();
    let unknown = latest(&store, &uncertain, 21);
    assert_eq!(unknown.used, None);
    assert_eq!(unknown.availability, Availability::Unavailable);
    assert!(!unknown.is_verified_live());
}

#[test]
fn conflicting_digests_and_out_of_order_measurements_leave_history_intact() {
    let mut store = Store::in_memory().unwrap();
    let registration = source(
        &mut store,
        1,
        11,
        SourceKind::SupportedApi,
        ScopeKind::VerifiedAccount,
    );
    let initial = QuotaSnapshot {
        provider_measured_at_ms: Some(8),
        ..percent(&registration, "rolling")
    };
    store.store_quota(&initial).unwrap();
    for (id, received, measured) in [
        (1, 15, Some(14)),
        (2, 9, Some(9)),
        (3, 20, Some(6)),
        (4, 20, Some(21)),
    ] {
        let bad = QuotaSnapshot {
            identity: [id; 32],
            received_at_ms: received,
            provider_measured_at_ms: measured,
            used: Some(600_000),
            ..initial.clone()
        };
        assert!(store.store_quota(&bad).is_err());
        let view = latest(&store, &initial, 20);
        assert_eq!(view.used, initial.used);
        assert_eq!(view.received_at_ms, 10);
        assert_eq!(view.provider_measured_at_ms, Some(8));
    }
    // A failed transaction does not consume the new observation identity.
    let retry = QuotaSnapshot {
        identity: [2; 32],
        received_at_ms: 15,
        provider_measured_at_ms: Some(12),
        used: Some(600_000),
        ..initial
    };
    store.store_quota(&retry).unwrap();
    assert_eq!(latest(&store, &retry, 20).used, Some(600_000));
}

#[test]
fn scales_bounds_custom_units_and_provider_reported_overage_are_preserved() {
    let mut store = Store::in_memory().unwrap();
    let registered = source(
        &mut store,
        1,
        11,
        SourceKind::SupportedApi,
        ScopeKind::VerifiedAccount,
    );
    let original = percent(&registered, "rolling");
    for (unit, scale, used) in [
        (QuotaUnit::Percent, 2, 6400),
        (QuotaUnit::Percent, 4, 1_000_001),
        (QuotaUnit::Requests, 1, 10),
        (QuotaUnit::Tokens, 4, 100),
        (QuotaUnit::Credits, 7, 7),
        (QuotaUnit::Credits, 2, -1),
    ] {
        let bad = QuotaSnapshot {
            unit,
            scale,
            used: Some(used),
            ..original.clone()
        };
        assert!(store.store_quota(&bad).is_err());
    }
    assert!(store.latest_quota(&original.query, 20).unwrap().is_none());
    let custom = QuotaUnit::Custom(QuotaKey::new("compute_units").unwrap());
    let overage = QuotaSnapshot {
        unit: custom.clone(),
        scale: 2,
        total: Some(500),
        used: Some(650),
        fresh_until_ms: None,
        ..original
    };
    store.store_quota(&overage).unwrap();
    let view = latest(&store, &overage, 20);
    assert_eq!(view.unit, custom);
    assert_eq!(view.total, Some(500));
    assert_eq!(view.used, Some(650));
    assert_eq!(view.remaining, None);
    assert!(view.stale);
}
