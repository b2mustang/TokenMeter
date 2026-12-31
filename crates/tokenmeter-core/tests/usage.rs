//! Numeric examples and adapters here are entirely synthetic.
use std::sync::atomic::{AtomicBool, Ordering};
use tokenmeter_core::quota::{
    Attribution, Availability, QuotaKey, QuotaQuery, QuotaSnapshot, QuotaUnit,
};
use tokenmeter_core::storage::{
    Coverage, Provider, ScopeKind, SourceKind, SourceRegistration, Store, StoreError,
};
use tokenmeter_core::usage::*;
use tokenmeter_core::usage_store::{
    EventKind, IngestBatch, Outcome, Overlap, SourceIdentity, StreamCheckpoint, UsageObservation,
};
use uuid::Uuid;

#[test]
fn claude_sums_only_disjoint_input_categories() {
    let raw = ReportedUsage {
        input: Some(100),
        output: Some(25),
        cache_read: Some(60),
        cache_write: Some(40),
        cache_write_5m: Some(30),
        cache_write_1h: Some(10),
        ..Default::default()
    };
    let normalized = normalize(UsageSemantics::ClaudeV1, raw).unwrap();
    assert_eq!(normalized.counts.input_total, Some(200));
    assert_eq!(normalized.counts.normalized_total, Some(225));
    assert_eq!(normalized.counts.cache_write_5m, Some(30));
    let missing = normalize(
        UsageSemantics::ClaudeV1,
        ReportedUsage {
            cache_write: None,
            ..raw
        },
    )
    .unwrap();
    assert_eq!(missing.counts.input_uncached, Some(100));
    assert_eq!(missing.counts.input_total, None);
    assert_eq!(missing.quality, UsageQuality::Partial);
}

#[test]
fn codex_inclusive_and_input_only_are_distinct_contracts() {
    let raw = ReportedUsage {
        input: Some(100),
        output: Some(30),
        cache_read: Some(20),
        reasoning: Some(10),
        total: Some(130),
        ..Default::default()
    };
    let verified = normalize(UsageSemantics::CodexV1, raw).unwrap();
    assert_eq!(verified.counts.input_uncached, Some(80));
    assert_eq!(verified.counts.normalized_total, Some(130));
    assert_eq!(verified.counts.reasoning, Some(10));
    let input_only = normalize(UsageSemantics::CodexInputOnlyV1, raw).unwrap();
    assert_eq!(input_only.counts.input_total, Some(100));
    assert_eq!(input_only.counts.output_total, None);
    assert_eq!(input_only.counts.reasoning, None);
    assert_eq!(input_only.reported, raw);
    assert_eq!(input_only.counts.normalized_total, None);
}

#[test]
fn codex_cache_writes_are_a_part_of_input() {
    let raw = |cache_read, cache_write| ReportedUsage {
        input: Some(100),
        output: Some(30),
        cache_read,
        cache_write,
        total: Some(130),
        ..Default::default()
    };
    for (cached, written, uncached) in [
        (Some(20), Some(0), Some(80)),
        (Some(20), Some(30), Some(50)),
        (Some(20), Some(80), Some(0)),
        (None, Some(30), None),
    ] {
        let counts = normalize(UsageSemantics::CodexV1, raw(cached, written))
            .unwrap()
            .counts;
        assert_eq!(
            (counts.cache_write, counts.input_uncached),
            (written, uncached)
        );
        assert_eq!(counts.normalized_total, Some(130));
    }
    for (cached, written) in [(Some(20), Some(81)), (None, Some(101))] {
        assert_eq!(
            normalize(UsageSemantics::CodexV1, raw(cached, written)),
            Err(NormalizationError::InvalidBreakdown)
        );
    }
}

#[test]
fn unrecognized_semantics_preserve_raw_numbers_only() {
    for semantics in [
        UsageSemantics::ClaudeV1,
        UsageSemantics::CodexV1,
        UsageSemantics::CodexInputOnlyV1,
        UsageSemantics::OllamaV1,
        UsageSemantics::LmStudioV1,
    ] {
        assert_eq!(UsageSemantics::from_key(semantics.as_str()), semantics);
    }
    let unsupported = UsageSemantics::from_key("codex_inclusive_v2");
    assert_eq!(unsupported, UsageSemantics::Unknown);
    let raw = ReportedUsage {
        input: Some(100),
        total: Some(130),
        ..Default::default()
    };
    let normalized = normalize(unsupported, raw).unwrap();
    assert_eq!(normalized.reported, raw);
    assert_eq!(
        normalized.counts,
        TokenCounts {
            provider_reported_total: Some(130),
            ..Default::default()
        }
    );
    assert_eq!(normalized.quality, UsageQuality::Partial);
}

#[test]
fn local_runtime_final_counters_preserve_missing_and_zero() {
    let raw = ReportedUsage {
        input: Some(100),
        output: Some(30),
        ..Default::default()
    };
    let ollama = normalize(UsageSemantics::OllamaV1, raw).unwrap();
    let duration = UsageDurations {
        output_eval_duration_ns: Some(1_500_000_000),
        ..Default::default()
    };
    assert_eq!(
        duration.output_tokens_per_second(&ollama.counts),
        Some(20.0)
    );
    assert_eq!(ollama.counts.input_total, Some(100));
    assert_eq!(ollama.counts.cache_read, None);
    assert_eq!(
        UsageDurations {
            output_eval_duration_ns: Some(0),
            ..duration
        }
        .output_tokens_per_second(&ollama.counts),
        None
    );
    let raw = ReportedUsage {
        input: Some(80),
        output: Some(20),
        total: Some(100),
        ..Default::default()
    };
    let lm = normalize(UsageSemantics::LmStudioV1, raw).unwrap();
    assert_eq!(lm.counts.normalized_total, Some(100));
    assert_eq!(lm.counts.provider_reported_total, Some(100));
    assert_eq!(lm.counts.input_uncached, None);
    let zero = normalize(
        UsageSemantics::LmStudioV1,
        ReportedUsage {
            output: Some(0),
            total: None,
            ..raw
        },
    )
    .unwrap();
    let absent = normalize(
        UsageSemantics::LmStudioV1,
        ReportedUsage {
            output: None,
            total: None,
            ..raw
        },
    )
    .unwrap();
    assert_eq!(zero.counts.normalized_total, Some(80));
    assert_eq!(absent.counts.normalized_total, None);
}

#[test]
fn contradictions_and_invalid_quantities_are_explicit() {
    let conflicting = normalize(
        UsageSemantics::LmStudioV1,
        ReportedUsage {
            input: Some(80),
            output: Some(20),
            total: Some(90),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(conflicting.quality, UsageQuality::Conflict);
    assert_eq!(conflicting.counts.provider_reported_total, Some(90));
    assert_eq!(conflicting.counts.normalized_total, Some(100));
    for (mapping, raw, expected) in [
        (
            UsageSemantics::Unknown,
            ReportedUsage {
                reasoning: Some(-1),
                ..Default::default()
            },
            NormalizationError::Negative,
        ),
        (
            UsageSemantics::CodexV1,
            ReportedUsage {
                input: Some(i64::MAX),
                output: Some(1),
                ..Default::default()
            },
            NormalizationError::Overflow,
        ),
        (
            UsageSemantics::CodexV1,
            ReportedUsage {
                input: Some(20),
                cache_read: Some(21),
                ..Default::default()
            },
            NormalizationError::InvalidBreakdown,
        ),
        (
            UsageSemantics::LmStudioV1,
            ReportedUsage {
                output: Some(10),
                reasoning: Some(11),
                ..Default::default()
            },
            NormalizationError::InvalidBreakdown,
        ),
        (
            UsageSemantics::ClaudeV1,
            ReportedUsage {
                cache_write: Some(10),
                cache_write_5m: Some(11),
                ..Default::default()
            },
            NormalizationError::InvalidBreakdown,
        ),
        (
            UsageSemantics::ClaudeV1,
            ReportedUsage {
                cache_write: Some(10),
                cache_write_5m: Some(6),
                cache_write_1h: Some(5),
                ..Default::default()
            },
            NormalizationError::InvalidBreakdown,
        ),
    ] {
        assert_eq!(normalize(mapping, raw), Err(expected));
    }
    assert_eq!(
        UsageDurations {
            load_duration_ns: Some(-1),
            ..Default::default()
        }
        .validate(),
        Err(NormalizationError::Negative)
    );
    let wire = serde_json::to_value(TokenCounts {
        input_total: Some(i64::MAX),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(wire["inputTotal"], i64::MAX.to_string());
    assert!(wire["outputTotal"].is_null());
}

#[test]
fn codex_cumulative_delta_requires_continuity_and_a_verified_replay_boundary() {
    let baseline = CounterCheckpoint {
        epoch: 3,
        input: Some(100),
        cached: Some(40),
        output: Some(20),
        ..Default::default()
    };
    let next = CounterCheckpoint {
        input: Some(120),
        cached: Some(50),
        output: Some(25),
        reasoning: Some(2),
        ..baseline
    };
    let delta = ReportedUsage {
        input: Some(20),
        cache_read: Some(10),
        output: Some(5),
        ..Default::default()
    };
    assert_eq!(
        codex_counter_update(None, baseline, None, false),
        Ok(CounterUpdate::Baseline)
    );
    assert_eq!(
        codex_counter_update(Some(baseline), next, None, false),
        Ok(CounterUpdate::Usage(delta))
    );
    assert_eq!(
        codex_counter_update(Some(baseline), baseline, None, false),
        Ok(CounterUpdate::Ambiguous)
    );
    assert_eq!(
        codex_counter_update(Some(baseline), baseline, Some(delta), true),
        Ok(CounterUpdate::Replay)
    );
    assert_eq!(
        codex_counter_update(Some(next), baseline, None, false),
        Ok(CounterUpdate::Baseline)
    );
    assert_eq!(
        codex_counter_update(
            Some(baseline),
            CounterCheckpoint { epoch: 4, ..next },
            None,
            false
        ),
        Ok(CounterUpdate::Baseline)
    );
    let last = ReportedUsage {
        input: Some(3),
        output: Some(2),
        ..Default::default()
    };
    assert_eq!(
        codex_counter_update(Some(baseline), next, Some(last), false),
        Ok(CounterUpdate::Usage(last))
    );
}

#[test]
fn checkpoints_end_on_bounded_complete_records() {
    assert_eq!(complete_record_prefix(b"1\n2\n3", 5, 3), Ok(4));
    assert_eq!(complete_record_prefix(b"1\n2\n3", 1, 3), Ok(2));
    assert_eq!(complete_record_prefix(b"1\r\n2\r", 2, 2), Ok(3));
    assert_eq!(complete_record_prefix(b"123", 1, 3), Ok(0));
    assert_eq!(complete_record_prefix(b"123\n", 1, 3), Ok(4));
    assert_eq!(
        complete_record_prefix(b"1234", 1, 3),
        Err(RecordBoundaryError::OversizedRecord)
    );
}

/// Test-only, in-memory adapter, including explicit scope and timing metadata.
struct FixtureAdapter;

impl ProviderAdapter for FixtureAdapter {
    fn capabilities(&self) -> CapabilityDescriptor {
        CapabilityDescriptor {
            provider: Provider::Codex,
            adapter_version: 1,
            runtime_version: None,
            source_modes: &[SourceKind::Log, SourceKind::SupportedApi],
            coverage: &[Coverage::RequestEvents, Coverage::Quota],
            quota_units: &[QuotaUnit::Percent],
            limits: &[CollectionLimit::ObservedRequestsOnly],
        }
    }

    fn status(&self, source: &SourceRegistration) -> Result<CollectorStatus, CollectorError> {
        if self.capabilities().provider != source.provider {
            return Err(CollectorError::Unsupported);
        }
        Ok(CollectorStatus {
            state: CollectionState::Available,
            last_attempt_ms: Some(5),
            last_success_ms: Some(5),
            retry_at_ms: None,
        })
    }
}

impl UsageCollector for FixtureAdapter {
    fn collect(&self, request: &ImportRequest<'_>) -> Result<IngestBatch, CollectorError> {
        request.collection.check_cancellation()?;
        let source = request.collection.source;
        if source.coverage != Coverage::RequestEvents {
            return Err(CollectorError::Unsupported);
        }
        let consumed = request
            .cursor
            .map_or(0, |cursor| cursor.checkpoint.committed_offset);
        let next = StreamCheckpoint {
            parser_version: 1,
            committed_offset: 2,
            ..Default::default()
        };
        let observations = if consumed == 0 {
            vec![UsageObservation {
                identity: SourceIdentity::Record { ordinal: 0 },
                record_end_offset: 2,
                logical_alias: None,
                coverage: Overlap::Authoritative,
                kind: EventKind::TurnDelta,
                outcome: Outcome::Complete,
                model: None,
                project: None,
                event_at_ms: None,
                observed_at_ms: 5,
                semantics: UsageSemantics::CodexV1,
                reported: ReportedUsage {
                    input: Some(100),
                    output: Some(30),
                    ..Default::default()
                },
                durations: UsageDurations::default(),
            }]
        } else {
            vec![]
        };
        Ok(IngestBatch {
            source: source.id,
            stream: request.stream,
            expected_version: request.cursor.map_or(0, |c| c.state_version),
            observations,
            next,
            committed_at_ms: 5,
        })
    }
}

impl QuotaCollector for FixtureAdapter {
    fn quotas(
        &self,
        request: &CollectionRequest<'_>,
    ) -> Result<Vec<QuotaSnapshot>, CollectorError> {
        request.check_cancellation()?;
        if request.source.coverage != Coverage::Quota {
            return Err(CollectorError::Unsupported);
        }
        let query = QuotaQuery {
            source: request.source.id,
            scope: request.source.scope,
            model: None,
            metric: QuotaKey::new("allowance").unwrap(),
            window: QuotaKey::new("rolling").unwrap(),
        };
        Ok(vec![QuotaSnapshot {
            query,
            identity: [6; 32],
            unit: QuotaUnit::Percent,
            scale: 4,
            total: Some(1_000_000),
            used: Some(642_500),
            remaining: None,
            duration_ms: None,
            window_start_ms: None,
            reset_at_ms: None,
            received_at_ms: 5,
            provider_measured_at_ms: None,
            fresh_until_ms: None,
            availability: Availability::Partial,
            attribution: Attribution::Unknown,
        }])
    }
}

#[test]
fn split_adapter_contracts_return_scoped_sanitized_data_and_honor_cancellation() {
    let source = SourceRegistration {
        id: Uuid::from_u128(1),
        scope: Uuid::from_u128(2),
        host: Uuid::from_u128(3),
        provider: Provider::Codex,
        scope_kind: ScopeKind::UnknownIsolated,
        kind: SourceKind::Log,
        coverage: Coverage::RequestEvents,
        consented_at_ms: 0,
        adapter_version: 1,
    };
    let cancel = AtomicBool::new(false);
    assert!(CollectionRequest::new(&source, 0, &cancel).is_err());
    assert!(CollectionRequest::new(&source, 1025, &cancel).is_err());
    let request = ImportRequest {
        collection: CollectionRequest::new(&source, 1, &cancel).unwrap(),
        stream: [3; 32],
        cursor: None,
    };
    let usage: &dyn UsageCollector = &FixtureAdapter;
    assert_eq!(
        usage.status(&source).unwrap().state,
        CollectionState::Available
    );
    let batch = usage.collect(&request).unwrap();
    assert_eq!(batch.source, source.id);
    assert_eq!(batch.observations.len(), request.collection.limit());
    let observed = &batch.observations[0];
    assert_eq!(
        normalize(observed.semantics, observed.reported)
            .unwrap()
            .counts
            .normalized_total,
        Some(130)
    );
    cancel.store(true, Ordering::Relaxed);
    assert!(matches!(
        usage.collect(&request),
        Err(CollectorError::Canceled)
    ));
    let quota_source = SourceRegistration {
        id: Uuid::from_u128(4),
        scope: Uuid::from_u128(5),
        coverage: Coverage::Quota,
        kind: SourceKind::SupportedApi,
        ..source
    };
    cancel.store(false, Ordering::Relaxed);
    let quota_request = CollectionRequest::new(&quota_source, 1, &cancel).unwrap();
    let quota: &dyn QuotaCollector = &FixtureAdapter;
    let snapshots = quota.quotas(&quota_request).unwrap();
    assert_eq!(snapshots[0].query.scope, quota_source.scope);
    assert_eq!(snapshots[0].used, Some(642_500));
    assert_eq!(snapshots[0].provider_measured_at_ms, None);
}

#[test]
fn model_identity_respects_provider_revision_and_quantization_and_aliases_are_opt_in() {
    let mut store = Store::in_memory().unwrap();
    let name = RegistryLabel::new("synthetic-model").unwrap();
    let revision = RegistryLabel::new("2026.01").unwrap();
    let quantization = RegistryLabel::new("q4_k_m").unwrap();
    let known = store
        .register_model(
            Provider::Ollama,
            &name,
            Some(&revision),
            Some(&quantization),
        )
        .unwrap();
    assert_eq!(
        store
            .register_model(
                Provider::Ollama,
                &name,
                Some(&revision),
                Some(&quantization)
            )
            .unwrap(),
        known
    );
    assert_ne!(
        store
            .register_model(
                Provider::LmStudio,
                &name,
                Some(&revision),
                Some(&quantization)
            )
            .unwrap(),
        known
    );
    assert_ne!(
        store
            .register_model(Provider::Ollama, &name, Some(&revision), None)
            .unwrap(),
        known
    );
    assert_ne!(
        store
            .register_model(Provider::Ollama, &name, None, Some(&quantization))
            .unwrap(),
        known
    );
    for private in [
        "/private/SYNTHETIC",
        "C:\\private",
        "account@example.test",
        "prompt text",
        "",
    ] {
        assert!(RegistryLabel::new(private).is_err());
    }
    let project = Uuid::from_u128(555);
    let alias = RegistryLabel::new("test-project").unwrap();
    store.register_project(project, &alias, 5).unwrap();
    store.register_project(project, &alias, 6).unwrap();
    assert_eq!(
        store.register_project(project, &name, 7),
        Err(StoreError::Conflict)
    );
}

#[test]
fn offline_capability_updates_mark_only_the_matching_quota_scope_stale() {
    let mut store = Store::in_memory().unwrap();
    let source = SourceRegistration {
        id: Uuid::from_u128(6),
        scope: Uuid::from_u128(7),
        host: Uuid::from_u128(8),
        provider: Provider::Codex,
        scope_kind: ScopeKind::VerifiedAccount,
        kind: SourceKind::SupportedApi,
        coverage: Coverage::Quota,
        consented_at_ms: 0,
        adapter_version: 1,
    };
    store.register_source(&source).unwrap();
    let cancel = AtomicBool::new(false);
    let request = CollectionRequest::new(&source, 1, &cancel).unwrap();
    let mut snapshot = FixtureAdapter.quotas(&request).unwrap().remove(0);
    snapshot.fresh_until_ms = Some(100);
    snapshot.availability = Availability::Available;
    snapshot.attribution = Attribution::Verified;
    store.store_quota(&snapshot).unwrap();
    assert!(
        !store
            .latest_quota(&snapshot.query, 10)
            .unwrap()
            .unwrap()
            .stale
    );
    let offline = CollectorStatus {
        state: CollectionState::Offline,
        last_attempt_ms: Some(11),
        last_success_ms: Some(5),
        retry_at_ms: Some(15),
    };
    assert!(
        store
            .set_collector_status(source.id, Uuid::nil(), Coverage::Quota, offline)
            .is_err()
    );
    assert!(
        store
            .set_collector_status(source.id, source.scope, Coverage::AccountSummary, offline)
            .is_err()
    );
    store
        .set_collector_status(source.id, source.scope, Coverage::Quota, offline)
        .unwrap();
    assert!(
        store
            .latest_quota(&snapshot.query, 12)
            .unwrap()
            .unwrap()
            .stale
    );
    let older = CollectorStatus {
        state: CollectionState::Available,
        last_attempt_ms: Some(9),
        ..offline
    };
    assert_eq!(
        store.set_collector_status(source.id, source.scope, Coverage::Quota, older),
        Err(StoreError::Conflict)
    );
    assert!(
        store
            .latest_quota(&snapshot.query, 12)
            .unwrap()
            .unwrap()
            .stale
    );
}
