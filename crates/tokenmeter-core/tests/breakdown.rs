//! Synthetic events grouped by model and time.
use tokenmeter_core::energy::CloudAssumption;
use tokenmeter_core::pricing::ListCost;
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
        .usage_breakdown(scope, host, &[100, 200, 300], &[])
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
    // No price is known for an invented model, so nothing is priced as zero.
    let costs: Vec<_> = db
        .usage_breakdown(scope, host, &[100, 200, 300], &[])
        .unwrap()
        .into_iter()
        .map(|g| g.list_cost.unwrap())
        .collect();
    assert!(costs.iter().all(|c| c.priced == 0 && c.unpriced > 0));
    let other = db.usage_breakdown(Uuid::from_u128(8), host, &[0, 900], &[]);
    assert_eq!(other.unwrap(), []);
    let long: Vec<i64> = (0..=MAX_BUCKETS as i64 + 1).collect();
    for invalid in [&[][..], &[1], &[2, 1], &[1, 1], &long] {
        assert_eq!(
            db.usage_breakdown(scope, host, invalid, &[]),
            Err(StoreError::Invalid)
        );
    }
}

#[test]
fn each_request_is_priced_alone_and_only_when_it_counts() {
    let host = Uuid::from_u128(3);
    let mut db = Store::in_memory().unwrap();
    let mut fill = |n: u128, provider, name: &str, semantics, events: &[ReportedUsage]| {
        let (source, scope) = (Uuid::from_u128(10 + n), Uuid::from_u128(20 + n));
        let local = provider == Provider::Ollama;
        db.register_source(&SourceRegistration {
            id: source,
            scope,
            host,
            provider,
            scope_kind: match local {
                true => ScopeKind::LocalRuntime,
                false => ScopeKind::UnknownIsolated,
            },
            kind: match local {
                true => SourceKind::Gateway,
                false => SourceKind::Log,
            },
            coverage: Coverage::RequestEvents,
            consented_at_ms: 0,
            adapter_version: 1,
        })
        .unwrap();
        let label = RegistryLabel::new(name).unwrap();
        let model = db.register_model(provider, &label, None, None).unwrap();
        let observations = (1_u8..)
            .zip(events)
            .map(|(id, reported)| UsageObservation {
                identity: SourceIdentity::Native([id; 32]),
                logical_alias: None,
                coverage: Overlap::Authoritative,
                kind: EventKind::Request,
                outcome: Outcome::Complete,
                record_end_offset: i64::from(id),
                model: Some(model),
                project: None,
                event_at_ms: Some(150),
                observed_at_ms: 1,
                reported: *reported,
                semantics,
                durations: Default::default(),
            })
            .collect();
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
            observations,
        })
        .unwrap();
        let assumption = CloudAssumption {
            model: None,
            output_nwh: (1_000, 2_000),
            input_nwh: (10, 10),
        };
        let groups = db
            .usage_breakdown(scope, host, &[100, 200], &[assumption])
            .unwrap();
        assert_eq!(groups.len(), 1);
        let energy = groups[0].cloud_energy.as_ref();
        let energy = energy.map(|e| (e.low_nwh, e.high_nwh, e.estimated, e.left_out));
        let without = db.usage_breakdown(scope, host, &[100, 200], &[]).unwrap();
        assert_eq!(without[0].cloud_energy, None);
        (groups[0].list_cost.clone(), energy)
    };
    let claude = |input, output, total| ReportedUsage {
        input: Some(input),
        output,
        cache_read: Some(10_000),
        cache_write: Some(3_000),
        cache_write_5m: Some(1_000),
        cache_write_1h: Some(2_000),
        total,
        ..Default::default()
    };
    // Two requests under the size limit, together over it. One without an output
    // count, and one whose own total contradicts its parts.
    let events = [
        claude(80_000, Some(1_000), None),
        claude(80_000, Some(1_000), None),
        claude(80_000, None, None),
        claude(80_000, Some(1_000), Some(1)),
    ];
    let (cost, energy) = fill(
        1,
        Provider::ClaudeCode,
        "claude-haiku-5-5",
        UsageSemantics::ClaudeV1,
        &events,
    );
    let each = 80_000 * 100 + 10_000 * 10 + 1_000 * 125 + 2_000 * 200 + 1_000 * 500;
    assert_eq!(
        cost,
        Some(ListCost {
            nano_usd: 2 * each,
            priced: 2,
            at_least: 0,
            unpriced: 1,
        })
    );
    // Written and new input counts, and input read from the cache does not.
    let input = 2 * 83_000 * 10;
    let expected = (input + 2_000_000, input + 4_000_000, 2, 1);
    assert_eq!(energy, Some(expected));
    let codex = ReportedUsage {
        input: Some(1_000),
        cache_read: Some(100),
        output: Some(10),
        ..Default::default()
    };
    let (cost, energy) = fill(
        2,
        Provider::Codex,
        "gpt-6.2-sol",
        UsageSemantics::CodexV1,
        &[codex],
    );
    let expected = ListCost {
        nano_usd: 900 * 2_000 + 100 * 100 + 10 * 10_000,
        priced: 1,
        at_least: 1,
        unpriced: 0,
    };
    assert_eq!(cost, Some(expected));
    assert_eq!(energy, Some((9_000 + 10_000, 9_000 + 20_000, 1, 0)));
    // A model on this computer has no API price, whatever its name.
    let (local, energy) = fill(
        3,
        Provider::Ollama,
        "gpt-6.2-sol",
        UsageSemantics::OllamaV1,
        &[codex],
    );
    assert_eq!(local, None);
    assert_eq!(energy, None);
}

#[test]
fn variants_of_one_local_model_stay_apart() {
    let (source, scope, host) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
    let mut db = Store::in_memory().unwrap();
    db.register_source(&SourceRegistration {
        id: source,
        scope,
        host,
        provider: Provider::Ollama,
        scope_kind: ScopeKind::LocalRuntime,
        kind: SourceKind::Gateway,
        coverage: Coverage::RequestEvents,
        consented_at_ms: 0,
        adapter_version: 1,
    })
    .unwrap();
    let label = |text| RegistryLabel::new(text).unwrap();
    let mut observations = Vec::new();
    for (n, tag) in [
        (1, Some("8b")),
        (2, Some("32b")),
        (3, None),
        (4, Some("8b")),
    ] {
        let tag = tag.map(label);
        let model = db.register_model(Provider::Ollama, &label("synthetic"), tag.as_ref(), None);
        observations.push(UsageObservation {
            identity: SourceIdentity::Native([n; 32]),
            logical_alias: None,
            coverage: Overlap::Authoritative,
            kind: EventKind::Request,
            outcome: Outcome::Complete,
            record_end_offset: i64::from(n),
            model: Some(model.unwrap()),
            project: None,
            event_at_ms: Some(100),
            observed_at_ms: 1,
            reported: ReportedUsage {
                input: Some(10),
                output: Some(i64::from(n)),
                ..Default::default()
            },
            semantics: UsageSemantics::OllamaV1,
            durations: Default::default(),
        });
    }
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
        observations,
    })
    .unwrap();
    let groups: Vec<_> = db
        .usage_breakdown(scope, host, &[100, 200], &[])
        .unwrap()
        .into_iter()
        .map(|g| (g.model.unwrap(), g.summary.output.known_sum.unwrap()))
        .collect();
    let expected = [("synthetic", 3), ("synthetic:32b", 2), ("synthetic:8b", 5)];
    assert_eq!(groups, expected.map(|(name, sum)| (name.to_owned(), sum)));
}
