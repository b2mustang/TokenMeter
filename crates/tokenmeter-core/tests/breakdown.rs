//! Synthetic events grouped by model and time.
use tokenmeter_core::storage::{
    Coverage, Provider, ScopeKind, SourceKind, SourceRegistration, Store, StoreError,
};
use tokenmeter_core::usage::{RegistryLabel, ReportedUsage, UsageSemantics};
use tokenmeter_core::usage_store::*;
use uuid::Uuid;

#[test]
fn events_group_by_model_and_half_open_bucket_and_undated_events_stay_visible() {
    let (source, scope, host) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
    let mut db = Store::in_memory().unwrap();
    db.register_source(&SourceRegistration {
        id: source,
        scope,
        host,
        provider: Provider::Codex,
        scope_kind: ScopeKind::UnknownIsolated,
        kind: SourceKind::Log,
        coverage: Coverage::RequestEvents,
        consented_at_ms: 0,
        adapter_version: 1,
    })
    .unwrap();
    let label = RegistryLabel::new("synthetic-model").unwrap();
    let model = db
        .register_model(Provider::Codex, &label, None, None)
        .unwrap();
    let event = |n: u8, at, model| UsageObservation {
        identity: SourceIdentity::Native([n; 32]),
        logical_alias: None,
        coverage: Overlap::Authoritative,
        kind: EventKind::Request,
        outcome: Outcome::Complete,
        record_end_offset: i64::from(n),
        model,
        project: None,
        event_at_ms: at,
        observed_at_ms: 1,
        reported: ReportedUsage {
            input: Some(10),
            output: Some(i64::from(n)),
            ..Default::default()
        },
        semantics: UsageSemantics::CodexV1,
        durations: Default::default(),
    };
    db.ingest(&IngestBatch {
        source,
        stream: [9; 32],
        expected_version: 0,
        next: StreamCheckpoint {
            committed_offset: 100,
            parser_version: 1,
            ..Default::default()
        },
        committed_at_ms: 1,
        observations: vec![
            event(1, Some(99), Some(model)),
            event(2, Some(100), Some(model)),
            event(3, Some(199), Some(model)),
            event(4, Some(200), Some(model)),
            event(5, Some(200), None),
            event(6, Some(300), Some(model)),
            event(7, None, Some(model)),
        ],
    })
    .unwrap();
    let groups: Vec<_> = db
        .usage_breakdown(scope, host, &[100, 200, 300])
        .unwrap()
        .into_iter()
        .map(|g| (g.bucket, g.model, g.summary.output.known_sum.unwrap()))
        .collect();
    let name = || Some("synthetic-model".to_owned());
    assert_eq!(
        groups,
        [
            (None, name(), 7),
            (Some(0), name(), 5),
            (Some(1), None, 5),
            (Some(1), name(), 4),
        ]
    );
    let other = db.usage_breakdown(Uuid::from_u128(8), host, &[0, 900]);
    assert_eq!(other.unwrap(), []);
    let long: Vec<i64> = (0..=MAX_BUCKETS as i64 + 1).collect();
    for invalid in [&[][..], &[1], &[2, 1], &[1, 1], &long] {
        assert_eq!(
            db.usage_breakdown(scope, host, invalid),
            Err(StoreError::Invalid)
        );
    }
}
