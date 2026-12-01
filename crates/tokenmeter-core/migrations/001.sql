-- UTC timestamps use epoch milliseconds. Durations, scaled quantities and money
-- are integers; a missing measurement is NULL. The caller owns the transaction.
CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY CHECK (version > 0),
    checksum TEXT NOT NULL,
    applied_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE hosts (
    host_id TEXT PRIMARY KEY,
    display_alias TEXT,
    os_family TEXT NOT NULL CHECK (os_family IN ('windows', 'linux', 'macos')),
    architecture TEXT NOT NULL CHECK (architecture IN ('x86_64', 'aarch64')),
    created_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE providers (
    provider_id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('cloud', 'local')),
    display_name TEXT NOT NULL
) STRICT;
INSERT INTO providers VALUES
    ('claude_code', 'cloud', 'Claude Code'), ('codex', 'cloud', 'Codex'),
    ('ollama', 'local', 'Ollama'), ('lm_studio', 'local', 'LM Studio');

CREATE TABLE account_scopes (
    scope_id TEXT PRIMARY KEY,
    provider_id TEXT NOT NULL REFERENCES providers,
    kind TEXT NOT NULL CHECK (kind IN ('verified_account', 'local_runtime', 'unknown_isolated')),
    alias TEXT,
    scoped_identity_digest BLOB CHECK (length(scoped_identity_digest) = 32),
    created_at_ms INTEGER NOT NULL,
    UNIQUE (provider_id, scoped_identity_digest)
) STRICT;

CREATE TABLE models (
    model_id TEXT PRIMARY KEY,
    provider_id TEXT NOT NULL REFERENCES providers,
    model_key TEXT NOT NULL,
    display_name TEXT,
    revision TEXT,
    quantization TEXT,
    UNIQUE (provider_id, model_key)
) STRICT;

CREATE TABLE projects (
    project_id TEXT PRIMARY KEY,
    alias TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE collection_sources (
    source_id TEXT PRIMARY KEY,
    scope_id TEXT NOT NULL REFERENCES account_scopes,
    host_id TEXT NOT NULL REFERENCES hosts,
    source_kind TEXT NOT NULL CHECK (source_kind IN ('log', 'gateway', 'supported_api', 'manual', 'statusline')),
    adapter_version TEXT NOT NULL,
    coverage_kind TEXT NOT NULL CHECK (coverage_kind IN ('request_events', 'account_summary', 'quota', 'telemetry')),
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    consented_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    CHECK (enabled = 0 OR consented_at_ms IS NOT NULL),
    UNIQUE (source_id, scope_id)
) STRICT;
CREATE INDEX idx_source_scope ON collection_sources(scope_id);

-- A change of account or host starts a new source. Existing history retains
-- the original attribution even after the user disables the source.
CREATE TRIGGER source_identity BEFORE UPDATE OF scope_id, host_id, source_kind, coverage_kind ON collection_sources
WHEN (NEW.scope_id, NEW.host_id, NEW.source_kind, NEW.coverage_kind)
    IS NOT (OLD.scope_id, OLD.host_id, OLD.source_kind, OLD.coverage_kind)
BEGIN SELECT RAISE(ABORT, 'source_identity'); END;

CREATE TRIGGER isolated_source BEFORE INSERT ON collection_sources
WHEN (SELECT kind FROM account_scopes WHERE scope_id = NEW.scope_id) = 'unknown_isolated'
    AND EXISTS (SELECT 1 FROM collection_sources WHERE scope_id = NEW.scope_id AND source_id <> NEW.source_id)
BEGIN SELECT RAISE(ABORT, 'isolated_scope'); END;

CREATE TRIGGER scope_identity BEFORE UPDATE OF provider_id, kind, scoped_identity_digest ON account_scopes
WHEN (NEW.provider_id, NEW.kind, NEW.scoped_identity_digest)
    IS NOT (OLD.provider_id, OLD.kind, OLD.scoped_identity_digest)
BEGIN SELECT RAISE(ABORT, 'scope_identity'); END;

CREATE TRIGGER model_provider BEFORE UPDATE OF provider_id ON models
WHEN NEW.provider_id <> OLD.provider_id
BEGIN SELECT RAISE(ABORT, 'model_provider'); END;

CREATE TABLE collector_state (
    source_id TEXT NOT NULL REFERENCES collection_sources ON DELETE CASCADE,
    capability TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('available', 'partial', 'stale', 'not_configured',
        'unsupported', 'permission_denied', 'rate_limited', 'offline', 'error')),
    last_attempt_ms INTEGER,
    last_success_ms INTEGER,
    stale_after_ms INTEGER,
    next_retry_ms INTEGER,
    error_code TEXT,
    coverage_note_code TEXT,
    PRIMARY KEY (source_id, capability)
) STRICT;

CREATE TABLE ingest_cursors (
    source_id TEXT NOT NULL REFERENCES collection_sources,
    stream_digest BLOB NOT NULL CHECK (length(stream_digest) = 32),
    generation INTEGER NOT NULL CHECK (generation >= 0),
    committed_offset INTEGER NOT NULL CHECK (committed_offset >= 0),
    parser_version TEXT NOT NULL,
    state_version INTEGER NOT NULL CHECK (state_version >= 0),
    counter_epoch INTEGER CHECK (counter_epoch >= 0),
    last_cumulative_input INTEGER CHECK (last_cumulative_input >= 0),
    last_cumulative_output INTEGER CHECK (last_cumulative_output >= 0),
    last_cumulative_cached INTEGER CHECK (last_cumulative_cached >= 0),
    last_cumulative_reasoning INTEGER CHECK (last_cumulative_reasoning >= 0),
    last_cumulative_total INTEGER CHECK (last_cumulative_total >= 0),
    last_event_at_ms INTEGER,
    last_boundary_digest BLOB CHECK (length(last_boundary_digest) = 32),
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (source_id, stream_digest)
) STRICT;

CREATE TABLE usage_events (
    event_id TEXT PRIMARY KEY,
    scope_id TEXT NOT NULL REFERENCES account_scopes,
    host_id TEXT NOT NULL REFERENCES hosts,
    model_id TEXT REFERENCES models,
    project_id TEXT REFERENCES projects ON DELETE SET NULL,
    event_at_ms INTEGER,
    observed_at_ms INTEGER NOT NULL,
    event_kind TEXT NOT NULL CHECK (event_kind IN ('request', 'turn_delta')),
    outcome TEXT NOT NULL CHECK (outcome IN ('complete', 'partial', 'canceled', 'failed')),
    normalization_version TEXT NOT NULL,
    input_total INTEGER CHECK (input_total >= 0),
    input_uncached INTEGER CHECK (input_uncached >= 0 AND input_uncached <= input_total),
    cache_read INTEGER CHECK (cache_read >= 0 AND cache_read <= input_total),
    cache_write INTEGER CHECK (cache_write >= 0 AND cache_write <= input_total),
    cache_write_5m INTEGER CHECK (cache_write_5m >= 0 AND cache_write_5m <= cache_write),
    cache_write_1h INTEGER CHECK (cache_write_1h >= 0 AND cache_write_1h <= cache_write),
    output_total INTEGER CHECK (output_total >= 0),
    reasoning INTEGER CHECK (reasoning >= 0 AND reasoning <= output_total),
    provider_reported_total INTEGER CHECK (provider_reported_total >= 0),
    normalized_total INTEGER CHECK (normalized_total >= 0),
    total_duration_ns INTEGER CHECK (total_duration_ns >= 0),
    load_duration_ns INTEGER CHECK (load_duration_ns >= 0),
    prompt_eval_duration_ns INTEGER CHECK (prompt_eval_duration_ns >= 0),
    output_eval_duration_ns INTEGER CHECK (output_eval_duration_ns >= 0),
    quality TEXT NOT NULL CHECK (quality IN ('reported', 'derived', 'partial', 'conflict')),
    revision INTEGER NOT NULL CHECK (revision >= 1),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    unresolved_overlap INTEGER NOT NULL DEFAULT 0 CHECK (unresolved_overlap IN (0, 1)),
    -- Subtract known nonnegative integers to avoid promotion to REAL on overflow.
    CHECK (input_total IS NULL OR
        coalesce(input_uncached, 0) <= input_total - coalesce(cache_read, 0) - coalesce(cache_write, 0)),
    CHECK (cache_write IS NULL OR coalesce(cache_write_5m, 0) <= cache_write - coalesce(cache_write_1h, 0)),
    CHECK ((normalized_total IS NOT NULL) = (input_total IS NOT NULL AND output_total IS NOT NULL)),
    CHECK (normalized_total - input_total = output_total),
    UNIQUE (event_id, scope_id, host_id)
) STRICT;
CREATE INDEX idx_usage_scope_time ON usage_events(scope_id, event_at_ms);
CREATE INDEX idx_usage_model_time ON usage_events(model_id, event_at_ms);
CREATE INDEX idx_usage_host_time ON usage_events(host_id, event_at_ms);

CREATE TRIGGER usage_model_insert BEFORE INSERT ON usage_events WHEN NEW.model_id IS NOT NULL
    AND (SELECT provider_id FROM models WHERE model_id = NEW.model_id)
        <> (SELECT provider_id FROM account_scopes WHERE scope_id = NEW.scope_id)
BEGIN SELECT RAISE(ABORT, 'usage_model_scope'); END;
CREATE TRIGGER usage_model_update BEFORE UPDATE OF model_id ON usage_events WHEN NEW.model_id IS NOT NULL
    AND (SELECT provider_id FROM models WHERE model_id = NEW.model_id)
        <> (SELECT provider_id FROM account_scopes WHERE scope_id = NEW.scope_id)
BEGIN SELECT RAISE(ABORT, 'usage_model_scope'); END;
CREATE TRIGGER usage_identity BEFORE UPDATE OF scope_id, host_id ON usage_events
WHEN (NEW.scope_id, NEW.host_id) IS NOT (OLD.scope_id, OLD.host_id)
BEGIN SELECT RAISE(ABORT, 'usage_identity'); END;

CREATE TABLE event_observations (
    observation_id TEXT PRIMARY KEY,
    event_id TEXT NOT NULL REFERENCES usage_events ON DELETE CASCADE,
    source_id TEXT NOT NULL REFERENCES collection_sources,
    source_event_digest BLOB NOT NULL CHECK (length(source_event_digest) = 32),
    revision INTEGER NOT NULL CHECK (revision >= 1),
    observed_at_ms INTEGER NOT NULL,
    adapter_version TEXT NOT NULL,
    semantics_key TEXT NOT NULL,
    field_presence_mask INTEGER NOT NULL CHECK (field_presence_mask >= 0),
    sanitized_metrics_digest BLOB NOT NULL CHECK (length(sanitized_metrics_digest) = 32),
    outcome TEXT NOT NULL DEFAULT 'complete' CHECK (outcome IN ('complete', 'partial', 'canceled', 'failed')),
    provider_input INTEGER CHECK (provider_input >= 0),
    provider_output INTEGER CHECK (provider_output >= 0),
    provider_cache_read INTEGER CHECK (provider_cache_read >= 0),
    provider_cache_write INTEGER CHECK (provider_cache_write >= 0),
    provider_cache_write_5m INTEGER CHECK (provider_cache_write_5m >= 0 AND provider_cache_write_5m <= provider_cache_write),
    provider_cache_write_1h INTEGER CHECK (provider_cache_write_1h >= 0 AND provider_cache_write_1h <= provider_cache_write),
    provider_reasoning INTEGER CHECK (provider_reasoning >= 0),
    provider_total INTEGER CHECK (provider_total >= 0),
    reported_unit TEXT NOT NULL DEFAULT 'tokens' CHECK (reported_unit = 'tokens'),
    UNIQUE (source_id, source_event_digest)
) STRICT;
CREATE INDEX idx_observation_event ON event_observations(event_id);
CREATE TRIGGER observation_scope BEFORE INSERT ON event_observations WHEN NOT EXISTS (
    SELECT 1 FROM collection_sources s JOIN usage_events e
        ON e.scope_id = s.scope_id AND e.host_id = s.host_id
    WHERE e.event_id = NEW.event_id AND s.source_id = NEW.source_id AND s.coverage_kind = 'request_events'
)
BEGIN SELECT RAISE(ABORT, 'observation_scope'); END;
CREATE TRIGGER observation_identity BEFORE UPDATE OF event_id, source_id, source_event_digest ON event_observations
WHEN (NEW.source_id, NEW.source_event_digest) IS NOT (OLD.source_id, OLD.source_event_digest)
    OR (NEW.event_id <> OLD.event_id AND (
        EXISTS (SELECT 1 FROM event_aliases WHERE event_id = OLD.event_id)
        OR NOT EXISTS (SELECT 1 FROM usage_events former JOIN usage_events replacement
            ON (former.scope_id, former.host_id, former.event_kind) =
               (replacement.scope_id, replacement.host_id, replacement.event_kind)
            WHERE former.event_id = OLD.event_id AND replacement.event_id = NEW.event_id)))
BEGIN SELECT RAISE(ABORT, 'observation_identity'); END;

-- An updated source observation must not destroy the counters used to produce an
-- earlier canonical revision. Only sanitized typed fields enter this history.
CREATE TABLE event_observation_revisions (
    observation_id TEXT NOT NULL REFERENCES event_observations ON DELETE CASCADE,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    observed_at_ms INTEGER NOT NULL,
    adapter_version TEXT NOT NULL,
    semantics_key TEXT NOT NULL,
    field_presence_mask INTEGER NOT NULL CHECK (field_presence_mask >= 0),
    sanitized_metrics_digest BLOB NOT NULL CHECK (length(sanitized_metrics_digest) = 32),
    outcome TEXT NOT NULL DEFAULT 'complete' CHECK (outcome IN ('complete', 'partial', 'canceled', 'failed')),
    provider_input INTEGER CHECK (provider_input >= 0),
    provider_output INTEGER CHECK (provider_output >= 0),
    provider_cache_read INTEGER CHECK (provider_cache_read >= 0),
    provider_cache_write INTEGER CHECK (provider_cache_write >= 0),
    provider_cache_write_5m INTEGER CHECK (provider_cache_write_5m >= 0),
    provider_cache_write_1h INTEGER CHECK (provider_cache_write_1h >= 0),
    provider_reasoning INTEGER CHECK (provider_reasoning >= 0),
    provider_total INTEGER CHECK (provider_total >= 0),
    reported_unit TEXT NOT NULL CHECK (reported_unit = 'tokens'),
    PRIMARY KEY (observation_id, revision),
    UNIQUE (observation_id, sanitized_metrics_digest)
) STRICT;
CREATE TRIGGER archive_observation BEFORE UPDATE OF revision ON event_observations WHEN NEW.revision <> OLD.revision
BEGIN
    SELECT CASE WHEN NEW.revision <> OLD.revision + 1 THEN RAISE(ABORT, 'observation_revision') END;
    INSERT INTO event_observation_revisions VALUES (
        OLD.observation_id, OLD.revision, OLD.observed_at_ms, OLD.adapter_version, OLD.semantics_key,
        OLD.field_presence_mask, OLD.sanitized_metrics_digest, OLD.outcome, OLD.provider_input, OLD.provider_output,
        OLD.provider_cache_read, OLD.provider_cache_write, OLD.provider_cache_write_5m, OLD.provider_cache_write_1h,
        OLD.provider_reasoning, OLD.provider_total, OLD.reported_unit
    );
END;

CREATE TABLE event_aliases (
    scope_id TEXT NOT NULL,
    host_id TEXT NOT NULL,
    namespace TEXT NOT NULL,
    logical_event_digest BLOB NOT NULL CHECK (length(logical_event_digest) = 32),
    event_id TEXT NOT NULL,
    PRIMARY KEY (scope_id, host_id, namespace, logical_event_digest),
    FOREIGN KEY (event_id, scope_id, host_id) REFERENCES usage_events(event_id, scope_id, host_id) ON DELETE CASCADE
) STRICT;
CREATE INDEX idx_alias_event ON event_aliases(event_id);

CREATE TABLE account_usage_buckets (
    bucket_id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES collection_sources,
    metric_key TEXT NOT NULL,
    window_start_ms INTEGER NOT NULL,
    window_end_ms INTEGER NOT NULL CHECK (window_end_ms > window_start_ms),
    model_id TEXT REFERENCES models,
    dimension_key TEXT NOT NULL,
    quantity INTEGER NOT NULL CHECK (quantity >= 0),
    unit TEXT NOT NULL,
    observed_at_ms INTEGER NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    UNIQUE (source_id, metric_key, window_start_ms, window_end_ms, dimension_key),
    CHECK (dimension_key = coalesce(model_id, 'total'))
) STRICT;
CREATE TRIGGER bucket_source BEFORE INSERT ON account_usage_buckets WHEN NOT EXISTS (
    SELECT 1 FROM collection_sources s JOIN account_scopes a USING (scope_id)
    WHERE s.source_id = NEW.source_id AND s.coverage_kind = 'account_summary'
        AND (NEW.model_id IS NULL OR a.provider_id = (SELECT provider_id FROM models WHERE model_id = NEW.model_id))
)
BEGIN SELECT RAISE(ABORT, 'bucket_scope'); END;
CREATE TRIGGER bucket_identity BEFORE UPDATE OF source_id, model_id, dimension_key ON account_usage_buckets
WHEN (NEW.source_id, NEW.model_id, NEW.dimension_key) IS NOT (OLD.source_id, OLD.model_id, OLD.dimension_key)
BEGIN SELECT RAISE(ABORT, 'bucket_scope'); END;

CREATE TABLE quota_snapshots (
    snapshot_id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    metric_key TEXT NOT NULL,
    window_key TEXT NOT NULL,
    window_duration_ms INTEGER CHECK (window_duration_ms > 0),
    model_id TEXT REFERENCES models,
    dimension_key TEXT NOT NULL CHECK (dimension_key = coalesce(model_id, 'total')),
    unit TEXT NOT NULL CHECK (unit IN ('percent', 'tokens', 'requests', 'credits', 'custom')),
    unit_label TEXT,
    scale INTEGER NOT NULL CHECK (scale BETWEEN 0 AND 6),
    total_value INTEGER CHECK (total_value >= 0),
    used_value INTEGER CHECK (used_value >= 0),
    remaining_value INTEGER CHECK (remaining_value >= 0),
    window_start_ms INTEGER,
    reset_at_ms INTEGER CHECK (reset_at_ms > window_start_ms),
    observed_at_ms INTEGER NOT NULL,
    received_at_ms INTEGER NOT NULL,
    last_distinct_at_ms INTEGER NOT NULL CHECK (last_distinct_at_ms <= received_at_ms),
    provider_measured_at_ms INTEGER CHECK (provider_measured_at_ms <= received_at_ms),
    account_attribution TEXT NOT NULL DEFAULT 'unknown' CHECK (account_attribution IN ('verified', 'user_confirmed', 'unknown')),
    fresh_until_ms INTEGER,
    collection_mode TEXT NOT NULL CHECK (collection_mode IN ('automatic', 'manual')),
    status TEXT NOT NULL CHECK (status IN ('available', 'partial', 'unavailable')),
    source_snapshot_digest BLOB NOT NULL CHECK (length(source_snapshot_digest) = 32),
    FOREIGN KEY (source_id, scope_id) REFERENCES collection_sources(source_id, scope_id),
    UNIQUE (source_id, window_key, dimension_key, metric_key, source_snapshot_digest),
    CHECK ((unit = 'custom') = (unit_label IS NOT NULL) AND (unit_label IS NULL OR length(unit_label) BETWEEN 1 AND 32)),
    CHECK (unit NOT IN ('tokens', 'requests') OR scale = 0),
    CHECK (unit <> 'percent' OR (scale = 4 AND coalesce(total_value, 0) <= 1000000
        AND coalesce(used_value, 0) <= 1000000 AND coalesce(remaining_value, 0) <= 1000000)),
    CHECK (status <> 'unavailable' OR (total_value IS NULL AND used_value IS NULL AND remaining_value IS NULL)),
    CHECK (status <> 'available' OR coalesce(total_value, used_value, remaining_value) IS NOT NULL)
) STRICT;
CREATE INDEX idx_quota_latest ON quota_snapshots(scope_id, metric_key, window_key, dimension_key, observed_at_ms DESC);
CREATE INDEX idx_quota_receipt ON quota_snapshots(source_id, metric_key, window_key, dimension_key, received_at_ms DESC);
CREATE TRIGGER quota_source BEFORE INSERT ON quota_snapshots WHEN NOT EXISTS (
    SELECT 1 FROM collection_sources s JOIN account_scopes a USING (scope_id)
    WHERE s.source_id = NEW.source_id AND s.scope_id = NEW.scope_id AND s.coverage_kind = 'quota'
        AND (s.source_kind = 'manual') = (NEW.collection_mode = 'manual')
        AND (NEW.model_id IS NULL OR a.provider_id = (SELECT provider_id FROM models WHERE model_id = NEW.model_id))
)
BEGIN SELECT RAISE(ABORT, 'quota_scope'); END;

CREATE TRIGGER quota_identity BEFORE UPDATE OF source_id, scope_id, model_id, dimension_key, collection_mode ON quota_snapshots
WHEN (NEW.source_id, NEW.scope_id, NEW.model_id, NEW.dimension_key, NEW.collection_mode)
    IS NOT (OLD.source_id, OLD.scope_id, OLD.model_id, OLD.dimension_key, OLD.collection_mode)
BEGIN SELECT RAISE(ABORT, 'quota_scope'); END;

CREATE TABLE sensors (
    sensor_id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES collection_sources,
    host_id TEXT NOT NULL REFERENCES hosts,
    kind TEXT NOT NULL CHECK (kind IN ('gpu', 'cpu', 'system_wall', 'other')),
    scope_key TEXT NOT NULL,
    coverage_group TEXT NOT NULL,
    method_key TEXT NOT NULL,
    source_version TEXT NOT NULL,
    label TEXT,
    counter_modulus_uwh INTEGER CHECK (counter_modulus_uwh > 0),
    created_at_ms INTEGER NOT NULL,
    UNIQUE (host_id, scope_key, method_key),
    UNIQUE (sensor_id, host_id, scope_key)
) STRICT;

CREATE TRIGGER sensor_registration BEFORE INSERT ON sensors WHEN NOT EXISTS (
    SELECT 1 FROM collection_sources WHERE source_id = NEW.source_id AND host_id = NEW.host_id
        AND coverage_kind = 'telemetry' AND enabled = 1 AND consented_at_ms IS NOT NULL
)
BEGIN SELECT RAISE(ABORT, 'sensor_source'); END;
CREATE TRIGGER sensor_identity BEFORE UPDATE OF source_id, host_id, scope_key ON sensors
WHEN (NEW.source_id, NEW.host_id, NEW.scope_key) IS NOT (OLD.source_id, OLD.host_id, OLD.scope_key)
BEGIN SELECT RAISE(ABORT, 'sensor_source'); END;

CREATE TABLE power_samples (
    sample_id TEXT PRIMARY KEY,
    sensor_id TEXT NOT NULL REFERENCES sensors,
    sample_key BLOB NOT NULL CHECK (length(sample_key) = 32),
    clock_epoch TEXT NOT NULL,
    sampled_at_ms INTEGER NOT NULL,
    monotonic_ns INTEGER NOT NULL CHECK (monotonic_ns >= 0),
    interval_ns INTEGER CHECK (interval_ns > 0),
    power_mw INTEGER CHECK (power_mw >= 0),
    energy_counter_uwh INTEGER CHECK (energy_counter_uwh >= 0),
    quality TEXT NOT NULL CHECK (quality IN ('valid', 'gap', 'reset', 'permission_denied', 'unsupported')),
    CHECK (quality <> 'valid' OR power_mw IS NOT NULL OR energy_counter_uwh IS NOT NULL),
    CHECK (quality NOT IN ('unsupported', 'permission_denied') OR (power_mw IS NULL AND energy_counter_uwh IS NULL)),
    UNIQUE (sensor_id, sample_key)
) STRICT;
CREATE INDEX idx_power_sensor_time ON power_samples(sensor_id, sampled_at_ms);
CREATE TRIGGER sample_consent BEFORE INSERT ON power_samples WHEN NOT EXISTS (
    SELECT 1 FROM sensors s JOIN collection_sources c USING (source_id)
    WHERE s.sensor_id = NEW.sensor_id AND c.enabled = 1 AND c.consented_at_ms IS NOT NULL
)
BEGIN SELECT RAISE(ABORT, 'sensor_consent'); END;

CREATE TABLE energy_methods (
    method_id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('local_integrated', 'local_counter', 'cloud_research', 'user_assumption')),
    method_key TEXT NOT NULL,
    version TEXT NOT NULL,
    citation_url TEXT,
    assumption_code TEXT,
    reviewed_at_ms INTEGER,
    UNIQUE (method_key, version)
) STRICT;

CREATE TABLE energy_estimates (
    energy_id TEXT PRIMARY KEY,
    energy_key BLOB NOT NULL UNIQUE CHECK (length(energy_key) = 32),
    kind TEXT NOT NULL CHECK (kind IN ('local', 'cloud')),
    host_id TEXT REFERENCES hosts,
    sensor_id TEXT,
    event_id TEXT REFERENCES usage_events ON DELETE CASCADE,
    method_id TEXT NOT NULL REFERENCES energy_methods,
    scope_key TEXT NOT NULL,
    start_at_ms INTEGER,
    end_at_ms INTEGER CHECK (end_at_ms > start_at_ms),
    measured_uwh INTEGER CHECK (measured_uwh >= 0),
    low_uwh INTEGER CHECK (low_uwh >= 0),
    high_uwh INTEGER CHECK (high_uwh >= low_uwh),
    covered_duration_ns INTEGER CHECK (covered_duration_ns >= 0),
    requested_duration_ns INTEGER CHECK (requested_duration_ns >= 0 AND requested_duration_ns >= covered_duration_ns),
    status TEXT NOT NULL CHECK (status IN ('available', 'partial', 'unavailable')),
    revision INTEGER NOT NULL CHECK (revision >= 1),
    calculated_at_ms INTEGER NOT NULL,
    FOREIGN KEY (sensor_id, host_id, scope_key) REFERENCES sensors(sensor_id, host_id, scope_key),
    CHECK ((kind = 'local' AND sensor_id IS NOT NULL AND host_id IS NOT NULL AND event_id IS NULL)
        OR (kind = 'cloud' AND sensor_id IS NULL AND event_id IS NOT NULL)),
    CHECK ((low_uwh IS NULL) = (high_uwh IS NULL)),
    CHECK ((status = 'unavailable' AND measured_uwh IS NULL AND low_uwh IS NULL)
        OR (status <> 'unavailable' AND ((measured_uwh IS NULL) <> (low_uwh IS NULL)))),
    CHECK (kind <> 'cloud' OR measured_uwh IS NULL),
    CHECK (kind <> 'local' OR status = 'unavailable' OR (start_at_ms IS NOT NULL AND end_at_ms IS NOT NULL))
) STRICT;
CREATE INDEX idx_energy_event ON energy_estimates(event_id);
CREATE INDEX idx_energy_sensor_time ON energy_estimates(sensor_id, start_at_ms);
CREATE TRIGGER energy_source BEFORE INSERT ON energy_estimates WHEN
    ((SELECT kind FROM energy_methods WHERE method_id = NEW.method_id) IN ('local_integrated', 'local_counter'))
        <> (NEW.kind = 'local') OR
    (NEW.host_id IS NOT NULL AND NEW.host_id <> (SELECT host_id FROM usage_events WHERE event_id = NEW.event_id)) OR
    (NEW.kind = 'cloud' AND NOT EXISTS (
        SELECT 1 FROM usage_events e JOIN account_scopes a USING (scope_id) JOIN providers p USING (provider_id)
        WHERE e.event_id = NEW.event_id AND e.scope_id = NEW.scope_key AND p.kind = 'cloud'
    ))
BEGIN SELECT RAISE(ABORT, 'energy_source'); END;
CREATE TRIGGER energy_identity BEFORE UPDATE OF kind, host_id, sensor_id, event_id, method_id, scope_key ON energy_estimates
WHEN (NEW.kind, NEW.host_id, NEW.sensor_id, NEW.event_id, NEW.method_id, NEW.scope_key)
    IS NOT (OLD.kind, OLD.host_id, OLD.sensor_id, OLD.event_id, OLD.method_id, OLD.scope_key)
BEGIN SELECT RAISE(ABORT, 'energy_source'); END;
CREATE TRIGGER method_identity BEFORE UPDATE ON energy_methods
BEGIN SELECT RAISE(ABORT, 'versioned_method'); END;

CREATE TABLE electricity_rates (
    rate_id TEXT PRIMARY KEY,
    rate_series TEXT NOT NULL CHECK (rate_series IN ('local_bill', 'cloud_assumption')),
    effective_from_ms INTEGER NOT NULL,
    currency TEXT NOT NULL CHECK (currency GLOB '[A-Z][A-Z][A-Z]'),
    micros_per_kwh INTEGER NOT NULL CHECK (micros_per_kwh >= 0),
    source_kind TEXT NOT NULL CHECK (source_kind IN ('user_bill', 'user_assumption', 'research')),
    tax_treatment TEXT NOT NULL CHECK (tax_treatment IN ('included', 'excluded', 'unknown')),
    source_label TEXT,
    created_at_ms INTEGER NOT NULL,
    CHECK ((rate_series = 'local_bill' AND source_kind = 'user_bill')
        OR (rate_series = 'cloud_assumption' AND source_kind IN ('user_assumption', 'research'))),
    UNIQUE (rate_series, effective_from_ms),
    UNIQUE (rate_id, rate_series, currency)
) STRICT;
CREATE TRIGGER rate_order BEFORE INSERT ON electricity_rates WHEN EXISTS (
    SELECT 1 FROM electricity_rates WHERE rate_series = NEW.rate_series AND effective_from_ms > NEW.effective_from_ms
)
BEGIN SELECT RAISE(ABORT, 'backdated_rate'); END;
CREATE TRIGGER immutable_rate_update BEFORE UPDATE ON electricity_rates
BEGIN SELECT RAISE(ABORT, 'immutable_rate'); END;
CREATE TRIGGER immutable_rate_delete BEFORE DELETE ON electricity_rates
BEGIN SELECT RAISE(ABORT, 'immutable_rate'); END;

CREATE TABLE electricity_costs (
    cost_id TEXT PRIMARY KEY,
    energy_id TEXT NOT NULL REFERENCES energy_estimates ON DELETE CASCADE,
    energy_revision INTEGER NOT NULL CHECK (energy_revision >= 1),
    rate_id TEXT REFERENCES electricity_rates,
    rate_series TEXT NOT NULL CHECK (rate_series IN ('local_bill', 'cloud_assumption')),
    segment_start_ms INTEGER,
    segment_end_ms INTEGER CHECK (segment_end_ms > segment_start_ms),
    currency TEXT,
    low_microcurrency INTEGER CHECK (low_microcurrency >= 0),
    high_microcurrency INTEGER CHECK (high_microcurrency >= low_microcurrency),
    status TEXT NOT NULL CHECK (status IN ('available', 'partial', 'unavailable')),
    calculation_version TEXT NOT NULL,
    calculated_at_ms INTEGER NOT NULL,
    segment_key TEXT NOT NULL,
    UNIQUE (energy_id, energy_revision, calculation_version, segment_key),
    FOREIGN KEY (rate_id, rate_series, currency) REFERENCES electricity_rates(rate_id, rate_series, currency),
    CHECK ((rate_id IS NULL) = (currency IS NULL)),
    CHECK ((low_microcurrency IS NULL) = (high_microcurrency IS NULL)),
    CHECK (low_microcurrency IS NULL OR rate_id IS NOT NULL),
    CHECK ((status = 'unavailable' AND low_microcurrency IS NULL)
        OR (status = 'available' AND low_microcurrency IS NOT NULL) OR status = 'partial')
) STRICT;
CREATE INDEX idx_cost_rate ON electricity_costs(rate_id);
CREATE TRIGGER cost_energy BEFORE INSERT ON electricity_costs WHEN NOT EXISTS (
    SELECT 1 FROM energy_estimates WHERE energy_id = NEW.energy_id AND revision = NEW.energy_revision
        AND (kind = 'local') = (NEW.rate_series = 'local_bill')
        AND (status <> 'unavailable' OR NEW.low_microcurrency IS NULL)
)
BEGIN SELECT RAISE(ABORT, 'cost_energy'); END;
CREATE TRIGGER immutable_cost BEFORE UPDATE ON electricity_costs
BEGIN SELECT RAISE(ABORT, 'versioned_cost'); END;
