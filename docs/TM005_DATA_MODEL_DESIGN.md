# TM-005 — Unified data model and provider contracts

**Status:** Engineering design and handoff; implementation and verification pending.  
**Issue:** [TM-005 / #5](https://github.com/b2mustang/TokenMeter/issues/5) | P0 | M1 Foundation  
**Inputs:** [PRD](PRD.md), [architecture](ARCHITECTURE.md), [test plan](TEST_PLAN.md), [energy methodology](ENERGY_METHODOLOGY.md), [ADR-001](ADR-001-SELECTIVE-REUSE.md), [TM-004](TM004_IMPLEMENTATION_PLAN.md).  
**Scope:** Data model, normalization contracts, provider/storage interfaces and synthetic acceptance plan. No production code, migrations, live collectors, provider credentials or tests executed by this planning task. Implementation choices below are proposed engineering defaults, not new owner-approved product requirements.

## 1. Architectural boundaries

Use the independent crates/tokenmeter-core workspace member established by TM-004. Add domain, normalization, provider interfaces and storage modules; keep Tauri, React, UI state and network clients out of domain. Prefer rusqlite with bundled SQLite (review pinned version, dependency licenses and native build on all targets). Initial schema requires SQLite >=3.37 for STRICT tables. Use a single coordinated writer, bounded queue, short transactions, per-connection foreign_keys=ON, local disk WAL mode, busy timeout, explicit synchronous durability policy (proposed FULL for data and cursor), parameterized queries and migration checksums. Read-only connections use consistent snapshots. Test DB and WAL files together; do not copy an active database file as a backup. No network share or sync folder. Native app-data directory chosen by shell and passed to storage; no implicit scanning.

Domain separates:
- Usage events = observed request/turn activity; immutable identity, versioned normalization.
- Quota snapshots = reported allowance states, not consumable events; latest by account + metric/window/source.
- Power samples = physical measurements/counters; not token events.
- Energy estimates = measured/derived or modeled energy with explicit scope, source, range and coverage.
- Electricity rates and cost calculations = independent effective-dated local and cloud rates, not subscription/API charges.
- Coverage = collector status and observed lower bounds; no claim of whole-account visibility.

The storage repository accepts sanitized typed values only. Raw payload parsing is temporary in memory; no arbitrary JSON blob columns. No credentials, prompts, responses, full local paths or provider account emails. Source locator (user-selected path/endpoint) lives in separately protected local configuration, never in export, logs or event rows. No remote DB/backend in MVP.

## 2. Entity relationship design

```mermaid
erDiagram
  HOST ||--o{ COLLECTION_SOURCE : owns
  PROVIDER ||--o{ ACCOUNT_SCOPE : scopes
  ACCOUNT_SCOPE ||--o{ COLLECTION_SOURCE : authorizes
  COLLECTION_SOURCE ||--o{ INGEST_CURSOR : checkpoints
  ACCOUNT_SCOPE ||--o{ USAGE_EVENT : records
  USAGE_EVENT ||--o{ EVENT_OBSERVATION : reconciles
  COLLECTION_SOURCE ||--o{ EVENT_OBSERVATION : observes
  MODEL ||--o{ USAGE_EVENT : classifies
  PROJECT ||--o{ USAGE_EVENT : optionally_attributes
  COLLECTION_SOURCE ||--o{ QUOTA_SNAPSHOT : reports
  COLLECTION_SOURCE ||--o{ COLLECTOR_STATE : monitors
  HOST ||--o{ SENSOR : contains
  SENSOR ||--o{ POWER_SAMPLE : produces
  ENERGY_METHOD ||--o{ ENERGY_ESTIMATE : derives
  USAGE_EVENT ||--o{ ENERGY_ESTIMATE : optionally_links
  SENSOR ||--o{ ENERGY_ESTIMATE : optionally_links
  ENERGY_ESTIMATE ||--o{ ELECTRICITY_COST : valued_as
  ELECTRICITY_RATE ||--o{ ELECTRICITY_COST : prices
```

Conceptual diagram; nullable links are clarified below. Telemetry and usage are correlated by time/host, never automatically asserted to be exact causal per-request energy.

## 3. SQLite schema specification v1

Notation: PK primary key; FK foreign key; UQ unique; NN not null; ? nullable; I INTEGER; T TEXT; B BLOB. All tables STRICT. Unless marked ?, fields NN. IDs are opaque locally generated UUID strings; source/native identifiers are scoped HMAC-SHA256 digests where necessary (32-byte BLOB) with stable local key managed outside DB. Do not hash conversation bodies. SQLite INTEGER is signed i64; Rust uses bounded checked conversions; token/power/duration values >=0, timestamps UTC epoch milliseconds (event timestamps may predate epoch). Store no REAL money, NaN or infinite values. TEXT enum values are checked; bounded lengths and safe codes validated in Rust. No freeform error text or raw payload column. Boolean I CHECK IN(0,1). All nullable metrics use NULL rather than sentinel zero.

### Registry and collection

| Table | Columns and keys |
|---|---|
| schema_migrations | version I PK, checksum T, applied_at_ms I |
| hosts | host_id T PK, display_alias T?, os_family T, architecture T, created_at_ms I; no serial/MAC/hostname by default |
| providers | provider_id T PK, kind T (cloud/local), display_name T; stable ids claude_code, codex, ollama, lm_studio; no authentication config |
| account_scopes | scope_id T PK, provider_id FK, kind T (verified_account/local_runtime/unknown_isolated), alias T?, scoped_identity_digest B?, created_at_ms I; UQ(provider_id, scoped_identity_digest) where known. Unknown scope created per consented source, never a shared magic NULL |
| models | model_id T PK, provider_id FK, model_key T, display_name T?, revision T?, quantization T?; UQ(provider_id, model_key) where model_key includes verified revision/quantization when known; no silent model alias guessing |
| projects | project_id T PK, alias T, created_at_ms I; user opt-in; no full path; unknown project NULL |
| collection_sources | source_id T PK, scope_id FK, host_id FK, source_kind T (log/gateway/supported_api/manual), adapter_version T, coverage_kind T (request_events/account_summary/quota/telemetry), enabled I, consented_at_ms I?, created_at_ms I; consent required before collection; config key derived from source_id |
| collector_state | source_id FK, capability T, state T, last_attempt_ms I?, last_success_ms I?, stale_after_ms I?, next_retry_ms I?, error_code T?, coverage_note_code T?; PK(source_id, capability); no tokens or raw error body |
| ingest_cursors | source_id FK, stream_digest B, generation I, committed_offset I, parser_version T, state_version I, last_cumulative_input I?, last_cumulative_output I?, last_cumulative_cached I?, last_cumulative_reasoning I?, last_cumulative_total I?, last_event_at_ms I?, last_boundary_digest B?, updated_at_ms I; PK(source_id, stream_digest); opaque stream identity, nonnegative offset/generation; persist only typed counter checkpoint metadata |

Account scope is provider-specific; cloud account can span sources on same host, local runtime gets explicit isolated scope. Different unknown accounts never merge. Validate models/provider scope and source host/account consistency via composite keys/triggers or repository checks within same transaction; test rejection of mismatches. Registry entries seeded by migration; actual account association only from authorized evidence.

### Usage events and observation identity

| Table | Columns and keys |
|---|---|
| usage_events | event_id T PK; scope_id FK; host_id FK; model_id FK?; project_id FK?; event_at_ms I?; observed_at_ms I; event_kind T (request/turn_delta); outcome T (complete/partial/canceled/failed); normalization_version T; input_total I?; input_uncached I?; cache_read I?; cache_write I?; cache_write_5m I?; cache_write_1h I?; output_total I?; reasoning I?; provider_reported_total I?; normalized_total I?; total_duration_ns I?; load_duration_ns I?; prompt_eval_duration_ns I?; output_eval_duration_ns I?; quality T (reported/derived/partial/conflict); revision I; created_at_ms I; updated_at_ms I |
| event_observations | observation_id T PK; event_id FK ON DELETE CASCADE; source_id FK; source_event_digest B; revision I; observed_at_ms I; adapter_version T; semantics_key T; field_presence_mask I; sanitized_metrics_digest B; UQ(source_id, source_event_digest); additional source-native numeric counters stored only if required and allowlisted by migration |
| event_aliases | scope_id FK, host_id FK, namespace T, logical_event_digest B, event_id FK ON DELETE CASCADE; PK(scope_id,host_id,namespace,logical_event_digest) |
| account_usage_buckets | bucket_id T PK, source_id FK, metric_key T, window_start_ms I, window_end_ms I, model_id FK?, dimension_key T, quantity I, unit T, observed_at_ms I, revision I, UQ(source_id,metric_key,window_start_ms,window_end_ms,dimension_key); separate account-level aggregate estimates, never additive to request history |

Dimension key is stable non-null canonical model/total bucket label; validate against model_id. Account aggregates only if supported and permitted. Prefer authoritative account summary for that specific coverage view; do not add to local event totals. No account-wide assumptions.

Checks: nonnegative counts and durations; cache_read/write <= input_total where known; uncached + cache_read + cache_write <= input_total when all known (exact partition only for semantics that certify it); cache_write_5m + cache_write_1h <= cache_write when known; reasoning <= output_total only where defined as subset; canonical normalized_total equals checked input_total+output_total when both known, otherwise NULL. Provider-reported total can disagree; preserve separately, flag conflict rather than use it as normalized_total. Missing event time remains unknown, not fabricated; observation time not substituted for actual time in historical charts without label. Rust performs checked arithmetic and i64 bounds validation before SQL. SQL CHECK NULL behavior is intentional; nonnullable required fields explicitly NN. Revision >=1.

### Quota snapshots

| Table | Columns and keys |
|---|---|
| quota_snapshots | snapshot_id T PK, source_id FK, scope_id FK, metric_key T, window_key T, window_duration_ms I?, model_id FK?, dimension_key T, unit T (percent/tokens/requests/credits/custom), unit_label T?, scale I, total_value I?, used_value I?, remaining_value I?, window_start_ms I?, reset_at_ms I?, observed_at_ms I, fresh_until_ms I?, collection_mode T (automatic/manual), status T (available/partial/unavailable), source_snapshot_digest B, UQ(source_id,source_snapshot_digest) |

Store quantities as scaled integers (value / 10^scale, scale 0..6). Percent scale=4, values 0..1,000,000 representing 0..100%; other units follow provider precision, integer tokens scale=0. Validate bounds and consistent units; overage used may exceed total if provider allows, do not clamp source figures. Custom units require safe label, never assume tokens. Derive 100-used% only when semantics confirm complement within same window; keep derived provenance in adapter semantics. Quotas may reset, overlap or change denominators; never sum or convert quota percentage into tokens. A missing reset stays NULL. Manual and automatic streams separate by source. Latest automatic successful snapshot selected for live card; stale if now > fresh_until or collector status indicates invalid auth/failed freshness. Manual shown separately with age; cannot pass RG-01. Unsupported/unavailable snapshot has no fabricated quantity. Index by scope, metric, window, dimension, observed time DESC. Multiple quota windows are independent.

### Telemetry, energy and cost

| Table | Columns and keys |
|---|---|
| sensors | sensor_id T PK, host_id FK, kind T (gpu/cpu/system_wall/other), scope_key T, coverage_group T, method_key T, source_version T, label T?, counter_modulus_uwh I?, created_at_ms I; UQ(host_id,scope_key,method_key) |
| power_samples | sample_id T PK, sensor_id FK, sample_key B, clock_epoch T, sampled_at_ms I, monotonic_ns I, interval_ns I?, power_mw I?, energy_counter_uwh I?, quality T (valid/gap/reset/permission_denied/unsupported), UQ(sensor_id,sample_key), CHECK valid requires >=1 numeric observation |
| energy_methods | method_id T PK, kind T (local_integrated/local_counter/cloud_research/user_assumption), method_key T, version T, citation_url T?, assumption_code T?, reviewed_at_ms I?, UQ(method_key,version); coefficients typed and versioned in later energy feature, no fabricated defaults |
| energy_estimates | energy_id T PK, energy_key B UQ, kind T (local/cloud), host_id FK?, sensor_id FK?, event_id FK? ON DELETE CASCADE, method_id FK, scope_key T, start_at_ms I?, end_at_ms I?, measured_uwh I?, low_uwh I?, high_uwh I?, covered_duration_ns I?, requested_duration_ns I?, status T (available/partial/unavailable), revision I, calculated_at_ms I; exactly measured value OR paired range OR no value for unavailable; nonnegative and low<=high |
| electricity_rates | rate_id T PK, rate_series T (local_bill/cloud_assumption), effective_from_ms I, currency T (ISO 4217), micros_per_kwh I, source_kind T (user_bill/user_assumption/research), tax_treatment T (included/excluded/unknown), source_label T?, created_at_ms I, UQ(rate_series,effective_from_ms); local source and cloud source separately validated |
| electricity_costs | cost_id T PK, energy_id FK ON DELETE CASCADE, energy_revision I, rate_id FK?, rate_series T, segment_start_ms I?, segment_end_ms I?, currency T?, low_microcurrency I?, high_microcurrency I?, status T (available/partial/unavailable), calculation_version T, calculated_at_ms I, segment_key T, UQ(energy_id,energy_revision,calculation_version,segment_key); currency matches rate; segment key includes rate revision selection; no price when no rate |

Power units milliwatts; duration nanoseconds (for intervals); energy micro-watt-hours (uWh, 1 kWh = 1,000,000,000 uWh); rate and cost in millionths of currency unit (USD 0.15 = 150000 micros/kWh). Use i128 checked intermediates and documented round-half-even to nearest integer at calculation boundary; validate before i64 persistence. UTC wall time labels observations, monotonic time integrates only within same clock_epoch; reboot/suspend/discontinuity establishes new epoch or gap. Do not integrate across an excessive sampling gap. Counter rollover only with known modulus and verified continuity; resets otherwise unknown. Sensors are overlapping by default; use coverage_group and explicit non-overlap evidence before summing. Wall/system vs component separate. Local energy estimate links sensor, host and interval; cloud event estimate links usage event and model method; no assumed exact local energy per token request. Unknown model/coefficient => unavailable; no zero. Range endpoints and measured values nonnegative; interval end > start for interval-based measurements. Single-event unknown timestamp cannot select historical rate.

Rates are separate immutable effective-dated series. Active rate at event time is latest effective_from <= event_time; derived end is next start, half-open [start,next). New future rate does not mutate earlier rows. Corrections/backdated rates require explicit recalculation/versioning, never silently rewrite stored result; v1 propose append-only new effective dates, reject conflicting same-effective-time insertion and disallow backdating before latest rate except explicit reviewed correction workflow. Preserve referenced rate and calculation version; changing local series never modifies cloud calculations. If energy spans a rate boundary, split at boundary using measured subintervals where available; if only total available and cannot defensibly allocate, mark cost partial/unavailable or explicitly label a proportional-time estimate. No invented distribution. No FX conversion in MVP; aggregate only same currency and scope. Costs from different calculation versions are alternatives, not additive; query one current generation per estimate, exclude superseded rows. Subscription charges and hypothetical API pricing are distinct domain values; reserve separate future tables for feature issue, never overload electricity rates.

## 4. Representative DDL (design excerpt, not a migration)

```sql
CREATE TABLE electricity_rates (
  rate_id TEXT PRIMARY KEY NOT NULL,
  rate_series TEXT NOT NULL CHECK(rate_series IN ('local_bill','cloud_assumption')),
  effective_from_ms INTEGER NOT NULL,
  currency TEXT NOT NULL CHECK(length(currency)=3 AND currency=upper(currency)),
  micros_per_kwh INTEGER NOT NULL CHECK(micros_per_kwh>=0),
  source_kind TEXT NOT NULL CHECK(source_kind IN ('user_bill','user_assumption','research')),
  tax_treatment TEXT NOT NULL CHECK(tax_treatment IN ('included','excluded','unknown')),
  source_label TEXT,
  created_at_ms INTEGER NOT NULL,
  UNIQUE(rate_series,effective_from_ms),
  CHECK((rate_series='local_bill' AND source_kind='user_bill')
     OR (rate_series='cloud_assumption' AND source_kind IN ('user_assumption','research')))
) STRICT;

CREATE TABLE event_aliases (
  scope_id TEXT NOT NULL REFERENCES account_scopes(scope_id),
  host_id TEXT NOT NULL REFERENCES hosts(host_id),
  namespace TEXT NOT NULL,
  logical_event_digest BLOB NOT NULL CHECK(length(logical_event_digest)=32),
  event_id TEXT NOT NULL REFERENCES usage_events(event_id) ON DELETE CASCADE,
  PRIMARY KEY(scope_id,host_id,namespace,logical_event_digest)
) STRICT;

CREATE INDEX idx_usage_scope_time
  ON usage_events(scope_id,event_at_ms);
CREATE INDEX idx_usage_model_time
  ON usage_events(model_id,event_at_ms);
CREATE INDEX idx_quota_latest
  ON quota_snapshots(scope_id,metric_key,window_key,dimension_key,observed_at_ms DESC);
CREATE INDEX idx_power_sensor_time
  ON power_samples(sensor_id,sampled_at_ms);
```

Implement remaining tables from dictionary; choose explicit restrictive/cascade FK behavior per deletion policy. SQLite CHECK constraints cannot contain cross-table lookups; enforce cross-table scope/rate/currency invariants transactionally or via triggers, test negative cases. Migration 001 in embedded SQL; apply within transaction and store checksum only after success; reject newer unknown schema, detect altered migration, test upgrade and rollback; do not drop/recreate history. Enable foreign keys on every connection before transactions. Include index on observation event_id and FK/query paths identified by EXPLAIN QUERY PLAN. Add daily rollups only after profiling; derive from canonical events not duplicated observations.

## 5. Rust domain and provider contracts

Illustrative signatures (not compiled source). Use newtypes for IDs, checked quantities and UTC/monotonic times; no Tauri dependency. Use serde only for sanitized DTO boundaries; JS-facing large i64 values serialized as decimal strings to avoid precision loss. Typed errors use safe code and retry metadata; never expose raw error bodies or credentials.

```rust
struct TokenCounts {
    input_total: Option<TokenCount>,
    input_uncached: Option<TokenCount>,
    cache_read: Option<TokenCount>,
    cache_write: Option<TokenCount>,
    cache_write_5m: Option<TokenCount>,
    cache_write_1h: Option<TokenCount>,
    output_total: Option<TokenCount>,
    reasoning: Option<TokenCount>,
    provider_reported_total: Option<TokenCount>,
    normalized_total: Option<TokenCount>,
}
enum CollectionStatus {
    Available, Partial, Stale, NotConfigured, Unsupported,
    PermissionDenied, RateLimited, Offline, Error,
}
enum QuotaUnit { Percent, Tokens, Requests, Credits, Custom }
enum CollectionMode { Automatic, Manual }
enum EnergyValue { Measured(MicroWh), Range { low: MicroWh, high: MicroWh }, Unavailable }
enum RateSeries { LocalBill, CloudAssumption }

trait ProviderAdapter: Send + Sync {
    fn capabilities(&self) -> CapabilityDescriptor;
    fn status(&self, scope: &SourceScope) -> Result<CollectorStatus, CollectorError>;
}
trait UsageCollector: ProviderAdapter {
    fn collect(&self, request: &ImportRequest) -> Result<UsageBatch, CollectorError>;
}
trait QuotaCollector: ProviderAdapter {
    fn quotas(&self, request: &QuotaRequest) -> Result<Vec<QuotaSnapshot>, CollectorError>;
}
trait UsageNormalizer {
    fn normalize(&self, observation: AllowedNumericObservation)
      -> Result<NormalizedObservation, NormalizationError>;
}
trait UsageRepository {
    fn commit_batch(&self, batch: UsageBatch) -> Result<ImportResult, StorageError>;
    fn query_usage(&self, query: UsageQuery) -> Result<UsagePage, StorageError>;
}
trait QuotaRepository {
    fn store_snapshots(&self, snapshots: &[QuotaSnapshot]) -> Result<(), StorageError>;
    fn latest(&self, query: QuotaQuery) -> Result<Vec<QuotaView>, StorageError>;
}
trait TelemetryCollector {
    fn discover(&self) -> Result<Vec<SensorDescriptor>, CollectorError>;
    fn sample(&self, sensor: SensorId) -> Result<PowerSample, CollectorError>;
}
trait EnergyCalculator {
    fn estimate(&self, request: EnergyRequest) -> Result<EnergyEstimate, CalculationError>;
}
trait RateRepository {
    fn rate_at(&self, series: RateSeries, at: UtcMillis)
      -> Result<Option<ElectricityRate>, StorageError>;
}
```

Use split capabilities instead of dummy unsupported implementations. CapabilityDescriptor includes provider, adapter/runtime version, supported source modes, quota units, coverage and known limits; source context explicitly consented. ImportRequest has source ID, bounded batch size, cancellation and typed checkpoint. UsageBatch includes expected cursor version, next cursor, normalized observations, safe diagnostics counters and coverage. No arbitrary payloads. Blocking signatures above are intentionally runtime-neutral; if async needed choose an object-safe explicit future or separate adapter runtime during implementation, never block UI thread. Database connection owned by dedicated worker or equivalent, avoid holding transaction across await/network call. Pure normalization and calculation types testable without Tauri or network.

## 6. Token normalization matrix

Canonical input_total includes all input categories counted by the provider for that event; cache reads/writes are breakdowns, not additions to normalized input. Canonical output_total includes reasoning only if provider semantics certify inclusion; reasoning is an optional breakdown. normalized_total = checked input_total + output_total when both known and semantics validated. Preserve reported total separately. Do not equate token counts across tokenizers to semantic workload or quota consumption.

| Source | Input mapping | Output mapping | Caching/reasoning and caveats |
|---|---|---|---|
| Claude Code (validated Claude-style usage) | input_tokens + cache_read_input_tokens + cache_creation_input_tokens when all required categories known | output_tokens | input_tokens is noncached/noncreation in documented Claude API usage; cache creation TTL detail subset, do not double-add. Reasoning subset only when separately reported and semantics verified; otherwise unknown. Log schema must be independently validated in TM-006. |
| Codex local session | input_tokens when confirmed inclusive of cached input | output_tokens only after validating reasoning inclusion for log version | cached_input_tokens subset; derive uncached when both known. Prefer last event delta; use cumulative difference only with verified same counter epoch. Store provider total separately; do not add reasoning by default or infer output inclusion from guessed equality. |
| Ollama native API | prompt_eval_count as reported; verify whether inclusive of optional cache counts for runtime/version | eval_count | prompt_eval_cached_count where exposed only after verifying semantics. Durations are ns; tokens/sec from output/eval_duration only if both known and duration>0. Final streaming record is authoritative where supported; incomplete => unknown/partial. |
| LM Studio OpenAI-compatible | usage.prompt_tokens | usage.completion_tokens | cache/reasoning details where exposed and semantics verified; usage.total_tokens separately. Request streaming usage only via documented supported option and preserve client semantics. Native REST variants require separate mapping version. |
| Unknown provider/version | NULL canonical fields if semantics not established | NULL if ambiguous | retain permitted reported numeric metrics in typed observation fields where applicable; surface partial/unsupported, not fabricated totals. |

Synthetic examples (not provider measurements):
- Claude 100 uncached + 60 cache-read + 40 cache-create (30 five-minute + 10 one-hour), 25 output => input_total=200, output_total=25, normalized_total=225, not 325. If cache-create absent and not documented as zero, input_total=NULL.
- Codex verified inclusive input 100/cache-read 20 and inclusive output 30/reasoning 10 => uncached=80, normalized_total=130, not 160. If output reasoning inclusion not known, leave canonical output/total unknown until validated; preserve provider-reported counters in observation schema.
- Ollama verified input 100, output 30, output eval 1.5 s => 20 output tokens/s; cache unavailable remains NULL.
- LM Studio final prompt 80, completion 20, reported total 100 => normalized_total=100, absent cache unknown.
- A real zero output is valid; missing output is NULL. Failed/canceled request with known usage may contribute known fields, but incomplete status remains visible.

Clarification: add typed per-observation provider_input, provider_output, provider_cache_read, provider_cache_write, provider_reasoning, provider_total and reported_unit/semantics_key columns to event_observations where observed numeric values differ from canonical counts; this is sanitized metadata, not raw payload. Preserve only allowlisted numeric fields and version.

## 7. Ingestion, revisions and deduplication

1. Source scope is explicit and non-null; logical alias derived from documented stable request/session identity, namespaced by provider/account/host and event kind, HMAC keyed locally. Do not merge unrelated requests by timestamp/model/token count.
2. For log records with no native stable id, use deterministic stream identity + generation + record position + event ordinal; repeat same observation updates no totals. Copy/rotation with no trustworthy logical ID cannot be proven identical: select authoritative source for overlapping coverage or mark unresolved overlap/exclude secondary source from consolidated totals until reviewed. Do not pretend heuristic is exact.
3. Canonical event and aliases represent one logical request/turn; event_observations record all source observations, never directly summed. New complete observation may supersede partial; choose deterministic source/quality precedence, preserve monotonic revision and safe provenance. Conflicting complete counts flag conflict and exclude affected derived totals pending reconciliation; no last-write-wins. Replay same digest is no-op. Update dependent energy/cost calculation generation or invalidate stale derivatives within transaction.
4. Codex cumulative checkpoint: same verified counter epoch and monotonic totals => subtract previous per field; identical cumulative values => no new event only when documented as duplicate; reset/negative delta => new epoch or partial status, never saturating subtraction hiding a reset. Last-usage delta and cumulative fallback must not both count same event. Child/fork replay ignored only with verified boundary metadata.
5. Read bounded files incrementally, complete newline only; preserve offset before partial record, resume on next batch. Detect rename/replacement/truncation, retain generation/alias where evidence permits; no raw line hash derived from conversation bodies. Reopen file carefully to avoid races, compare safe file metadata and allowed event identity. Parser version change requires explicitly versioned reparse, not second independent total.
6. BEGIN IMMEDIATE: validate expected cursor state_version; upsert source observations and canonical revisions, aliases, safe collector coverage and cursor in one transaction; commit only after all checks. Rollback on failure, retry boundedly. Crash before commit changes neither cursor nor totals. On cursor CAS conflict, re-read and re-collect. Error counters use safe codes only.
7. Aggregate canonical events per known event-time window, provider/model/scope and host; sum known metrics with explicit counts of missing/conflicted events and coverage. If all unknown => NULL; partial sums label observed lower bound where nonnegative and meaningful. Quota/latest and account summaries separate views. Local time grouping in application with IANA timezone and DST boundaries; use UTC half-open queries, never assume 24h local day.

History delete: pause collector, delete requested rows and dependent observations/aliases/derived costs transactionally, retain minimal non-sensitive high-water cursor to prevent immediate reimport of deleted history; explicit reset/reimport opt-in. Clear-all option deletes DB, WAL/SHM and app-owned scope keys/config after closing connections and with clear warning about source logs/external backups. No promise of forensic secure deletion. Retention default not approved; no automatic deletion until specified.

## 8. Energy and independent pricing examples

Trapezoidal integration for valid adjacent samples: average watts × interval seconds / 3600000 => kWh; do not span gaps. In integer units, power_mw × duration_ns / 3,600,000,000 (uWh); use sum of checked i128 products before rounding where feasible. Example 100 W × 1 hour = 0.1 kWh = 100,000,000 uWh. Energy counter delta already uWh; never sum instantaneous integration and same counter for same interval. Energy quality/coverage separate from estimate type. Cloud coefficients not selected here; use model/version citation and range, otherwise unavailable.

Electricity cost microcurrency = energy_uwh × micros_per_kwh / 1,000,000,000. Example 1 kWh local at $0.15 => 150000 microUSD; 1 kWh cloud at $0.08 => 80000 microUSD. Cloud range 0.5–1.5 kWh => $0.04–$0.12 at assumed $0.08/kWh. Changing local to $0.20 does not modify cloud result. Rate missing => unknown cost, not zero. Never add GPU estimate to wall measurement for same scope. Do not present combined provider and local electricity costs as customer's bill.

## 9. Synthetic verification matrix and definition of done

| Case | Expected |
|---|---|
| S01 initial migration/reopen/upgrade | Schema and indexes installed once, checksum verified, data preserved, FK violations rejected |
| S02 invalid values | Negative counts, out-of-range integer, invalid enum, mismatched scope/rate/currency and inconsistent ranges rejected |
| S03 normalization | Claude inclusive example=225; verified Codex=130; Ollama/LM Studio examples; missing/zero distinct; reasoning/cache no double count |
| S04 replay/idempotency | Same batch, same source repeat, overlapping stable logical aliases => one canonical event; ambiguous overlap not silently summed |
| S05 crash and rotation | Inject failure before cursor commit => rollback; partial line deferred; truncation/reset/replay correctly handled; parser version no double count |
| S06 revisions | Partial->complete revision changes one event; duplicate no-op; conflicting complete readings flag conflict and invalidate calculations |
| S07 quota | Two windows independent; unknown/reset/stale/overage/manual/automatic states; percent 64.25 stored 642500 at scale4; manual never satisfies RG-01 |
| S08 aggregation | Known/unknown groups, account summary not added to request totals, UTC/DST (23/25h), model unknown and host/account isolation |
| S09 telemetry | 100W*1h=0.1kWh, monotonic gap/suspend/counter reset and valid rollover; overlapping scopes not summed |
| S10 rates | 1kWh local/cloud at 0.15/0.08, independent changes, effective-date boundary, missing rate, different currency separate, range & integer overflow tests |
| S11 privacy and deletion | Synthetic secret/prompt/path canaries absent from DB/WAL/diagnostics/export; deletion cascades and no silent reimport; no live credentials |
| S12 headless and native CI | Core builds without Tauri; Rust format/clippy/test on Windows x64, Linux x64, macOS arm64; report evidence and limitations |

Release mapping: FR-03/07/10/11, T03/T07/T09/T10/T12/T13; provider-specific real tests remain TM-006–009; telemetry/calculation algorithms remain TM-010/M4. TM-005 implements storage and contract unit tests, minimal reference normalization and deterministic arithmetic tests; no provider network/client or full telemetry/energy engine. Exact SQL migration, code compilation and test results required before closing issue.

## 10. Developer handoff

Branch: feature/tm-005-data-model. Coordinate with TM-004 developer; plan can proceed now, but base integration on merged foundation or agreed branch so Cargo manifests/lockfile changes do not conflict. Do not create second independent workspace. Implement:
1. Domain newtypes, enums, structs and normalization semantics/version registry; typed safe errors and DTO boundary.
2. Schema migration 001 and storage repository (rusqlite bundled), migration/transaction tests, scoped identity and source checkpoints.
3. Provider capability/usage/quota and telemetry contracts with synthetic mock implementations only. No live authentication/gateway.
4. Canonical token mappings with synthetic fixture tests and explicit version gates; no OpenQuota code until TM-011 passes.
5. Rate/energy table validation and fixed-point arithmetic helpers; no real model coefficients or hardware polling.
6. Query/report semantics, deletion behavior and safe diagnostics tests; document unresolved P1 retention, refresh and project defaults.
7. Run cargo fmt --all -- --check, cargo clippy --workspace --all-targets --locked -- -D warnings, cargo test --workspace --locked; headless cargo test -p tokenmeter-core --locked; obtain native CI evidence from TM-004 matrix once available. Commit reviewed dependency/lockfile changes; record commands and results, schema version and known limitations.
8. Open PR referencing #5; keep issue open until tests and owner review satisfy acceptance. Do not publish releases, change visibility, introduce upstream source, store raw logs or modify unrelated code.

Suggested focused effort: domain/contract 3–5h, migrations/repositories 5–8h, normalization/dedup 4–7h, verification/documentation 4–6h (16–26h total, planning estimate only; excludes external delays and provider integration). Implementation defaults needing review: rusqlite bundled pinned version, HMAC key lifecycle and deletion, WAL durability/retention, actual provider schemas, historical rate correction workflow. No new project license decision.

## References

- [SQLite STRICT tables](https://www.sqlite.org/stricttables.html), [foreign keys](https://www.sqlite.org/foreignkeys.html), [WAL](https://sqlite.org/wal.html)
- [rusqlite](https://docs.rs/rusqlite/latest/rusqlite/)
- [Claude prompt caching](https://platform.claude.com/docs/en/build-with-claude/prompt-caching) (API semantics; local logs require validation)
- [Codex App Server](https://learn.chatgpt.com/docs/app-server) (permitted interfaces, version-dependent; quota integration is separate)
- [Ollama API](https://docs.ollama.com/api), [LM Studio API](https://lmstudio.ai/docs/developer/rest), [LM Studio API changelog](https://lmstudio.ai/docs/developer/api-changelog)

No upstream source copied. This is a design specification, not verified executable DDL or Rust code. Actual schema, dependency review, platform tests and live provider semantics remain pending. Automatic authorized Claude quota remains mandatory for release.
