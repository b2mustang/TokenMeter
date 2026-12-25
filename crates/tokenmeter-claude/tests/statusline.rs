//! Synthetic observations of the documented callback. No account or host integration.
use std::io::Cursor;

use tokenmeter_claude::statusline::*;
use tokenmeter_core::{
    quota::{Attribution, Availability},
    storage::{Coverage, Provider, ScopeKind, SourceKind, SourceRegistration, Store, StoreError},
};
use uuid::Uuid;

fn parse(input: &str) -> Result<StatusReport, StatusError> {
    parse_statusline(input.as_bytes())
}
fn percentage(text: &str) -> Result<StatusReport, StatusError> {
    parse(&format!(
        r#"{{"version":"2.1.90","rate_limits":{{"five_hour":{{"used_percentage":{text}}}}}}}"#
    ))
}

#[test]
fn accepts_documented_versions_flags_unreviewed_and_skips_all_unrelated_fields() {
    for (patch, reviewed) in [
        (80, true),
        (90, true),
        (333, true),
        (334, false),
        (339, false),
        (65535, false),
    ] {
        let original = format!(
            r#"{{"version":"2.1.{patch}","cwd":"SYNTHETIC_PRIVATE_PATH","session_id":"SYNTHETIC_PRIVATE_ID",
          "transcript_path":"SYNTHETIC_PRIVATE_PATH","workspace":{{"project_dir":"SYNTHETIC_PRIVATE_PATH"}},
          "arbitrary":{{"prompt":"SYNTHETIC_PRIVATE_CONTENT"}},"context_window":{{"used_percentage":91}},
          "rate_limits":{{"five_hour":{{"used_percentage":23.5,"resets_at":1738425600,"secret":"SYNTHETIC_PRIVATE_FIELD"}},
          "seven_day":{{"used_percentage":41.2,"resets_at":1738857600}},"spend_limit":{{"used_percentage":99,"used_usd":20}}}}}}"#
        );
        let report = parse(&original).unwrap();
        assert_eq!(report.version.to_string(), format!("2.1.{patch}"));
        assert_eq!(report.version.is_reviewed(), reviewed, "{patch}");
        assert_eq!(
            report.five_hour,
            Some(QuotaWindow {
                used_scale4: Some(235000),
                resets_at_ms: Some(1738425600000)
            })
        );
        assert_eq!(report.seven_day.unwrap().used_scale4, Some(412000));
        let json = serde_json::to_string(&report).unwrap();
        assert!(!json.contains("SYNTHETIC_PRIVATE"));
        assert!(!json.contains("spend_limit"));
        assert_eq!(serde_json::from_str::<StatusReport>(&json).unwrap(), report);
    }
    for version in [
        "2.1.79",
        "2.1.65536",
        "2.0.90",
        "2.2.0",
        "3.1.90",
        "2.1.090",
        "2.1.90-beta",
        "SYNTHETIC_PRIVATE_VERSION",
    ] {
        let err = parse(&format!(r#"{{"version":"{version}"}}"#)).unwrap_err();
        assert_eq!(err, StatusError::UnsupportedVersion);
        assert!(!err.to_string().contains(version));
    }
}

#[test]
fn percentages_convert_exactly_including_exponents_and_known_zero() {
    for (value, expected) in [
        ("0", 0),
        ("-0.0000", 0),
        ("0.0001", 1),
        ("1e-4", 1),
        ("23.500000", 235000),
        ("9425e-3", 94250),
        ("1.0000e2", 1000000),
    ] {
        assert_eq!(
            percentage(value).unwrap().five_hour.unwrap().used_scale4,
            Some(expected)
        );
    }
    for value in [
        "100.00001",
        "0.00001",
        "100.0001",
        "1e300",
        "1e-300",
        "-1",
        r#""23.5""#,
        "false",
        "{}",
    ] {
        assert!(percentage(value).is_err(), "{value}");
    }
    for (seconds, expected) in [("0", 0), ("9223372036854775", 9223372036854775000)] {
        let report = parse(&format!(
            r#"{{"version":"2.1.90","rate_limits":{{"seven_day":{{"resets_at":{seconds}}}}}}}"#
        ))
        .unwrap();
        assert_eq!(report.seven_day.unwrap().resets_at_ms, Some(expected));
    }
    for seconds in ["-1", "9223372036854776", "0.9", r#""1700000000""#] {
        assert!(
            parse(&format!(
                r#"{{"version":"2.1.90","rate_limits":{{"seven_day":{{"resets_at":{seconds}}}}}}}"#
            ))
            .is_err()
        );
    }
}

#[test]
fn omission_null_and_spend_limits_never_become_subscription_zero() {
    for fields in [
        "",
        r#","rate_limits":null"#,
        r#","rate_limits":{}"#,
        r#","rate_limits":{"five_hour":null,"spend_limit":{"used_percentage":0}}"#,
    ] {
        let report = parse(&format!(r#"{{"version":"2.1.90"{fields}}}"#)).unwrap();
        assert_eq!((report.five_hour, report.seven_day), (None, None));
    }
    let partial=parse(r#"{"version":"2.1.90","rate_limits":{"five_hour":{"used_percentage":null,"resets_at":50},"seven_day":{"used_percentage":0,"resets_at":null}}}"#).unwrap();
    let [five, week] = snapshots(
        &partial,
        Uuid::from_u128(1),
        Uuid::from_u128(2),
        Uuid::from_u128(3),
        10,
        AccountBinding::Unknown,
    )
    .unwrap();
    assert_eq!(
        (five.availability, five.used, five.reset_at_ms),
        (Availability::Unavailable, None, Some(50000))
    );
    assert_eq!(
        (week.availability, week.used, week.reset_at_ms),
        (Availability::Partial, Some(0), None)
    );
    assert_eq!((week.remaining, week.total), (Some(1000000), Some(1000000)));
    assert_eq!(five.attribution, Attribution::Unknown);
}

#[test]
fn rejects_wrong_shapes_duplicate_keys_oversize_and_tampered_spool() {
    for raw in [
        r#"["2.1.90",{}]"#,
        r#"{"version":"2.1.90","rate_limits":[]}"#,
        r#"{"version":"2.1.90","rate_limits":{"five_hour":[20,42]}}"#,
        r#"{"version":"2.1.90","version":"2.1.90"}"#,
        r#"{"version":"2.1.90","rate_limits":{"seven_day":{"used_percentage":20,"used_percentage":30}}}"#,
        r#"{"version":"2.1.90"} {}"#,
        "null",
    ] {
        assert!(parse(raw).is_err());
    }
    let mut stream = Cursor::new(vec![b' '; MAX_STATUSLINE_BYTES + 1000]);
    assert_eq!(
        parse_statusline(&mut stream),
        Err(StatusError::InputTooLarge)
    );
    assert_eq!(stream.position(), MAX_STATUSLINE_BYTES as u64 + 1);
    for stored in [
        r#"{"version":"2.1.90","five_hour":{"used_scale4":1000001}}"#,
        r#"{"version":"2.1.90","seven_day":{"resets_at_ms":25}}"#,
        r#"{"version":"2.1.90","session_id":"SYNTHETIC_ID"}"#,
        r#"{"version":"2.1.90","five_hour":{"payload":"SYNTHETIC_PROMPT"}}"#,
    ] {
        assert!(serde_json::from_str::<StatusReport>(stored).is_err());
    }
}

#[test]
fn ordered_receipts_replay_and_returning_values_survive_atomic_store_without_freshness_claim() {
    let mut db = Store::in_memory().unwrap();
    let source = Uuid::from_u128(1);
    let scope = Uuid::from_u128(2);
    db.register_source(&SourceRegistration {
        id: source,
        scope,
        host: Uuid::from_u128(3),
        provider: Provider::ClaudeCode,
        scope_kind: ScopeKind::UnknownIsolated,
        kind: SourceKind::Statusline,
        coverage: Coverage::Quota,
        consented_at_ms: 1,
        adapter_version: 1,
    })
    .unwrap();
    let query = quota_query(source, scope, WindowKind::FiveHour);
    let a = parse(
        r#"{"version":"2.1.90","rate_limits":{"five_hour":{"used_percentage":25,"resets_at":30}}}"#,
    )
    .unwrap();
    let b = percentage("70").unwrap();
    for (receipt, report, time, expected_distinct) in [
        (1, &a, 100, 100),
        (2, &a, 200, 100),
        (3, &b, 300, 300),
        (4, &a, 400, 400),
    ] {
        let pair = snapshots(
            report,
            source,
            scope,
            Uuid::from_u128(receipt),
            time,
            AccountBinding::UserConfirmed,
        )
        .unwrap();
        assert_ne!(pair[0].identity, pair[1].identity);
        db.store_quotas(&pair).unwrap();
        db.store_quotas(&pair).unwrap();
        let view = db.latest_quota(&query, time).unwrap().unwrap();
        assert_eq!(view.provider_measured_at_ms, None);
        assert_eq!(view.last_distinct_at_ms, expected_distinct);
        assert_eq!(view.received_at_ms, time);
        assert_eq!(view.attribution, Attribution::UserConfirmed);
        assert!(view.stale && !view.is_verified_live());
    }
    let replay = snapshots(
        &a,
        source,
        scope,
        Uuid::from_u128(1),
        100,
        AccountBinding::UserConfirmed,
    )
    .unwrap();
    db.store_quotas(&replay).unwrap();
    let old = snapshots(
        &b,
        source,
        scope,
        Uuid::from_u128(9),
        50,
        AccountBinding::UserConfirmed,
    )
    .unwrap();
    assert_eq!(db.store_quotas(&old), Err(StoreError::Conflict));
    let last = db.latest_quota(&query, 31000).unwrap().unwrap();
    assert_eq!(
        (
            last.used,
            last.last_distinct_at_ms,
            last.reset_at_ms,
            last.stale
        ),
        (Some(250000), 400, Some(30000), true)
    );
    assert!(
        db.latest_quota(
            &quota_query(source, Uuid::from_u128(33), WindowKind::FiveHour),
            400
        )
        .unwrap()
        .is_none()
    );
}
