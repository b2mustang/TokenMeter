//! Atomic commits of sanitized observation batches and their stream checkpoints.

use crate::storage::{Store, StoreError};
use crate::usage::{ReportedUsage, TokenCounts, UsageDurations, UsageSemantics, normalize};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

mod breakdown;
pub use breakdown::{MAX_BUCKETS, UsageGroup};
pub(crate) use breakdown::{check_boundaries, check_periods};

pub type IdentityDigest = [u8; 32];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StreamCheckpoint {
    pub generation: i64,
    /// First unread byte, after the last complete record.
    pub committed_offset: i64,
    pub parser_version: u32,
    pub counter_epoch: Option<i64>,
    pub cumulative_input: Option<i64>,
    pub cumulative_output: Option<i64>,
    pub cumulative_cached: Option<i64>,
    pub cumulative_reasoning: Option<i64>,
    pub cumulative_total: Option<i64>,
    pub last_event_at_ms: Option<i64>,
    pub boundary: Option<IdentityDigest>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StoredCursor {
    pub checkpoint: StreamCheckpoint,
    pub state_version: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EventRevision {
    pub id: Uuid,
    pub revision: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventKind {
    Request,
    TurnDelta,
}

impl EventKind {
    fn key(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::TurnDelta => "turn_delta",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Complete,
    Partial,
    Canceled,
    Failed,
}

impl Outcome {
    fn key(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
            Self::Canceled => "canceled",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum SourceIdentity {
    /// A stable source-scoped keyed digest from the collector.
    Native(IdentityDigest),
    /// Fallback derived from the opaque stream, generation, offset and ordinal.
    Record { ordinal: u32 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Overlap {
    Authoritative,
    PossiblyDuplicated,
}

#[derive(Clone, Debug)]
pub struct UsageObservation {
    pub identity: SourceIdentity,
    pub record_end_offset: i64,
    /// Keyed, stable identity shared across sources only within the same scope/host/kind.
    pub logical_alias: Option<IdentityDigest>,
    pub coverage: Overlap,
    pub kind: EventKind,
    pub outcome: Outcome,
    pub model: Option<Uuid>,
    pub project: Option<Uuid>,
    pub event_at_ms: Option<i64>,
    pub observed_at_ms: i64,
    pub reported: ReportedUsage,
    pub semantics: UsageSemantics,
    pub durations: UsageDurations,
}

pub struct IngestBatch {
    pub source: Uuid,
    pub stream: IdentityDigest,
    /// Zero denotes an absent checkpoint.
    pub expected_version: i64,
    pub next: StreamCheckpoint,
    pub committed_at_ms: i64,
    pub observations: Vec<UsageObservation>,
}

fn read_cursor(
    conn: &Connection,
    source: &str,
    stream: &IdentityDigest,
) -> Result<Option<StoredCursor>, StoreError> {
    Ok(conn.query_row(
        "SELECT generation, committed_offset, CAST(parser_version AS INTEGER), last_cumulative_input,
                last_cumulative_output, last_cumulative_cached, last_cumulative_reasoning,
                last_cumulative_total, last_event_at_ms, last_boundary_digest, state_version, counter_epoch
           FROM ingest_cursors WHERE source_id=?1 AND stream_digest=?2",
        params![source, stream],
        |r| Ok(StoredCursor {
            checkpoint: StreamCheckpoint { generation: r.get(0)?, committed_offset: r.get(1)?,
                parser_version: r.get(2)?, cumulative_input: r.get(3)?, cumulative_output: r.get(4)?,
                cumulative_cached: r.get(5)?, cumulative_reasoning: r.get(6)?, cumulative_total: r.get(7)?,
                last_event_at_ms: r.get(8)?, boundary: r.get(9)?, counter_epoch: r.get(11)? },
            state_version: r.get(10)?,
        }),
    ).optional()?)
}

impl Store {
    /// Resolve a source observation to its current canonical event, including
    /// any reconciliation with observations received through another source.
    pub fn event_for_observation(
        &self,
        source: Uuid,
        source_event_digest: &IdentityDigest,
    ) -> Result<Option<EventRevision>, StoreError> {
        let row: Option<(String, i64)> = self.conn.query_row(
            "SELECT e.event_id, e.revision FROM event_observations o JOIN usage_events e USING(event_id)
             WHERE o.source_id=?1 AND o.source_event_digest=?2",
            params![source.to_string(), source_event_digest],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?;
        row.map(|(id, revision)| {
            Ok(EventRevision {
                id: Uuid::parse_str(&id).map_err(|_| StoreError::Schema)?,
                revision,
            })
        })
        .transpose()
    }

    pub fn cursor(
        &self,
        source: Uuid,
        stream: &IdentityDigest,
    ) -> Result<Option<StoredCursor>, StoreError> {
        read_cursor(&self.conn, &source.to_string(), stream)
    }

    /// On a CAS conflict the caller must re-read the checkpoint before collecting again.
    /// A discarded or failed batch never advances the cursor.
    pub fn ingest(&mut self, batch: &IngestBatch) -> Result<i64, StoreError> {
        let source = batch.source.to_string();
        let next = &batch.next;
        if batch.observations.len() > 1024
            || next.generation < 0
            || next.committed_offset < 0
            || next.parser_version == 0
            || [
                next.counter_epoch,
                next.cumulative_input,
                next.cumulative_output,
                next.cumulative_cached,
                next.cumulative_reasoning,
                next.cumulative_total,
            ]
            .into_iter()
            .flatten()
            .any(|n| n < 0)
        {
            return Err(StoreError::Invalid);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let registered = tx
            .query_row(
                "SELECT s.scope_id, s.host_id, s.adapter_version, a.provider_id
             FROM collection_sources s JOIN account_scopes a USING(scope_id)
             WHERE s.source_id=?1 AND s.enabled=1 AND s.consented_at_ms IS NOT NULL
               AND s.coverage_kind='request_events'",
                [&source],
                |row| {
                    Ok(Origin {
                        source: source.clone(),
                        scope: row.get(0)?,
                        host: row.get(1)?,
                        adapter: row.get(2)?,
                        provider: row.get(3)?,
                    })
                },
            )
            .optional()?
            .ok_or(StoreError::Invalid)?;
        let old = read_cursor(&tx, &source, &batch.stream)?;
        let previous_version = old.as_ref().map_or(0, |old| old.state_version);
        if batch.expected_version != previous_version {
            return Err(StoreError::Conflict);
        }
        let start_offset = match old.as_ref().map(|old| &old.checkpoint) {
            Some(old) if old.generation == next.generation => {
                if next.committed_offset < old.committed_offset
                    || old.parser_version != next.parser_version
                {
                    return Err(StoreError::Conflict);
                }
                old.committed_offset
            }
            Some(old) if old.generation.checked_add(1) == Some(next.generation) => 0,
            None if next.generation == 0 => 0,
            _ => return Err(StoreError::Conflict),
        };
        for observation in &batch.observations {
            if observation.record_end_offset <= start_offset
                || observation.record_end_offset > next.committed_offset
            {
                return Err(StoreError::Invalid);
            }
            ingest_observation(&tx, &registered, batch, observation)?;
        }
        let version = previous_version.checked_add(1).ok_or(StoreError::Invalid)?;
        tx.execute(
            "INSERT INTO ingest_cursors(source_id,stream_digest,generation,committed_offset,parser_version,
             state_version,last_cumulative_input,last_cumulative_output,last_cumulative_cached,
             last_cumulative_reasoning,last_cumulative_total,last_event_at_ms,last_boundary_digest,updated_at_ms,counter_epoch)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
             ON CONFLICT(source_id,stream_digest) DO UPDATE SET generation=excluded.generation,
             committed_offset=excluded.committed_offset,parser_version=excluded.parser_version,
             state_version=excluded.state_version,last_cumulative_input=excluded.last_cumulative_input,
             last_cumulative_output=excluded.last_cumulative_output,last_cumulative_cached=excluded.last_cumulative_cached,
             last_cumulative_reasoning=excluded.last_cumulative_reasoning,last_cumulative_total=excluded.last_cumulative_total,
             last_event_at_ms=excluded.last_event_at_ms,last_boundary_digest=excluded.last_boundary_digest,
             updated_at_ms=excluded.updated_at_ms,counter_epoch=excluded.counter_epoch",
            params![source,batch.stream,next.generation,next.committed_offset,next.parser_version.to_string(),version,
                    next.cumulative_input,next.cumulative_output,next.cumulative_cached,next.cumulative_reasoning,
                    next.cumulative_total,next.last_event_at_ms,next.boundary,batch.committed_at_ms,next.counter_epoch],
        )?;
        tx.execute(
            "INSERT INTO collector_state(source_id,capability,state,last_attempt_ms,last_success_ms)
             VALUES (?1,'usage','available',?2,?2) ON CONFLICT(source_id,capability) DO UPDATE SET
             state='available',last_attempt_ms=excluded.last_attempt_ms,last_success_ms=excluded.last_success_ms,
             next_retry_ms=NULL,error_code=NULL",
            params![source, batch.committed_at_ms],
        )?;
        tx.commit()?;
        Ok(version)
    }
}

struct Origin {
    source: String,
    scope: String,
    host: String,
    adapter: String,
    provider: String,
}

fn identity(batch: &IngestBatch, obs: &UsageObservation) -> IdentityDigest {
    match obs.identity {
        SourceIdentity::Native(digest) => digest,
        SourceIdentity::Record { ordinal } => {
            let mut hash = Sha256::new();
            hash.update(b"TokenMeter/record/v1");
            hash.update(batch.stream);
            hash.update(batch.next.generation.to_be_bytes());
            hash.update(obs.record_end_offset.to_be_bytes());
            hash.update(ordinal.to_be_bytes());
            hash.finalize().into()
        }
    }
}

fn reported_values(raw: ReportedUsage) -> [Option<i64>; 8] {
    [
        raw.input,
        raw.output,
        raw.cache_read,
        raw.cache_write,
        raw.cache_write_5m,
        raw.cache_write_1h,
        raw.reasoning,
        raw.total,
    ]
}

fn canonical_values(counts: TokenCounts, durations: UsageDurations) -> [Option<i64>; 14] {
    [
        counts.input_total,
        counts.input_uncached,
        counts.cache_read,
        counts.cache_write,
        counts.cache_write_5m,
        counts.cache_write_1h,
        counts.output_total,
        counts.reasoning,
        counts.provider_reported_total,
        counts.normalized_total,
        durations.total_duration_ns,
        durations.load_duration_ns,
        durations.prompt_eval_duration_ns,
        durations.output_eval_duration_ns,
    ]
}

fn observation_digest(obs: &UsageObservation) -> IdentityDigest {
    let mut hash = Sha256::new();
    for key in [obs.kind.key(), obs.outcome.key(), obs.semantics.as_str()] {
        hash.update(key.as_bytes());
        hash.update([0]);
    }
    let durations = obs.durations;
    for value in reported_values(obs.reported).into_iter().chain([
        obs.event_at_ms,
        durations.total_duration_ns,
        durations.load_duration_ns,
        durations.prompt_eval_duration_ns,
        durations.output_eval_duration_ns,
    ]) {
        hash.update([value.is_some() as u8]);
        hash.update(value.unwrap_or_default().to_be_bytes());
    }
    for id in [obs.model, obs.project] {
        hash.update([id.is_some() as u8]);
        hash.update(id.unwrap_or_default().as_bytes());
    }
    hash.update([
        obs.logical_alias.is_some() as u8,
        (obs.coverage == Overlap::PossiblyDuplicated) as u8,
    ]);
    hash.update(obs.logical_alias.unwrap_or_default());
    hash.finalize().into()
}

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
struct Canonical {
    metrics: [Option<i64>; 14],
    semantics: String,
    outcome: String,
    model: Option<String>,
    project: Option<String>,
    event_at: Option<i64>,
}

impl Canonical {
    // Prefer usable complete counters, then a richer observation. Stable typed values
    // break ties, so ingesting compatible sources in reverse produces the same result.
    fn rank(&self) -> (bool, bool, usize, &Self) {
        (
            self.metrics[9].is_some(),
            self.outcome == "complete",
            self.metrics.iter().flatten().count(),
            self,
        )
    }
}

fn conflicts_with_complete_history(
    conn: &Connection,
    id: &str,
    incoming: &Canonical,
    coalescing: bool,
) -> Result<bool, StoreError> {
    if !coalescing && incoming.outcome != "complete" {
        return Ok(false);
    }
    let mut seen = [None; 10];
    if incoming.outcome == "complete" {
        seen.copy_from_slice(&incoming.metrics[..10]);
    }
    // The richest canonical reading can omit a field that two other complete readings
    // disagree about. Compare every reported revision, including superseded observations.
    let mut query=conn.prepare_cached("SELECT semantics_key,provider_input,provider_output,provider_cache_read,
            provider_cache_write,provider_cache_write_5m,provider_cache_write_1h,provider_reasoning,provider_total
        FROM event_observations WHERE event_id=?1 AND outcome='complete'
        UNION ALL SELECT r.semantics_key,r.provider_input,r.provider_output,r.provider_cache_read,r.provider_cache_write,
            r.provider_cache_write_5m,r.provider_cache_write_1h,r.provider_reasoning,r.provider_total
        FROM event_observation_revisions r JOIN event_observations o USING(observation_id)
        WHERE o.event_id=?1 AND r.outcome='complete'")?;
    let mut rows = query.query([id])?;
    while let Some(r) = rows.next()? {
        let key: String = r.get(0)?;
        let reported = ReportedUsage {
            input: r.get(1)?,
            output: r.get(2)?,
            cache_read: r.get(3)?,
            cache_write: r.get(4)?,
            cache_write_5m: r.get(5)?,
            cache_write_1h: r.get(6)?,
            reasoning: r.get(7)?,
            total: r.get(8)?,
        };
        let counts = normalize(UsageSemantics::from_key(&key), reported)
            .map_err(|_| StoreError::Database)?
            .counts;
        let older = canonical_values(counts, UsageDurations::default());
        for (known, value) in seen.iter_mut().zip(older) {
            if let Some(value) = value {
                if known.is_some_and(|old| old != value) {
                    return Ok(true);
                }
                *known = Some(value);
            }
        }
    }
    Ok(false)
}

struct StoredEvent {
    value: Canonical,
    quality: String,
    unresolved: bool,
    kind: String,
}

fn read_event(conn: &Connection, id: &str, origin: &Origin) -> Result<StoredEvent, StoreError> {
    Ok(conn.prepare_cached("SELECT input_total,input_uncached,cache_read,cache_write,cache_write_5m,cache_write_1h,
               output_total,reasoning,provider_reported_total,normalized_total,total_duration_ns,
               load_duration_ns,prompt_eval_duration_ns,output_eval_duration_ns,
               normalization_version,outcome,model_id,project_id,event_at_ms,quality,unresolved_overlap,event_kind
             FROM usage_events WHERE event_id=?1 AND scope_id=?2 AND host_id=?3")?.query_row(params![id,origin.scope,origin.host],
            |r| { let mut metrics = [None;14];
                  for (i,m) in metrics.iter_mut().enumerate() { *m=r.get(i)?; }
                  Ok(StoredEvent{value:Canonical{metrics,semantics:r.get(14)?,outcome:r.get(15)?,model:r.get(16)?,
                       project:r.get(17)?,event_at:r.get(18)?},quality:r.get(19)?,unresolved:r.get(20)?,kind:r.get(21)?})
            })?)
}

fn ingest_observation(
    conn: &Connection,
    origin: &Origin,
    batch: &IngestBatch,
    obs: &UsageObservation,
) -> Result<(), StoreError> {
    if obs
        .semantics
        .provider_key()
        .is_some_and(|provider| provider != origin.provider)
    {
        return Err(StoreError::Invalid);
    }
    let usage = normalize(obs.semantics, obs.reported).map_err(|_| StoreError::Invalid)?;
    obs.durations.validate().map_err(|_| StoreError::Invalid)?;
    let incoming = Canonical {
        metrics: canonical_values(usage.counts, obs.durations),
        semantics: obs.semantics.as_str().to_owned(),
        outcome: obs.outcome.key().to_owned(),
        model: obs.model.map(|v| v.to_string()),
        project: obs.project.map(|v| v.to_string()),
        event_at: obs.event_at_ms,
    };
    if let Some(model) = &incoming.model {
        let valid: bool = conn
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM models WHERE model_id=?1 AND provider_id=?2)",
            )?
            .query_row(params![model, origin.provider], |r| r.get(0))?;
        if !valid {
            return Err(StoreError::Invalid);
        }
    }
    if let Some(project) = &incoming.project {
        let valid: bool = conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM projects WHERE project_id=?1)")?
            .query_row([project], |r| r.get(0))?;
        if !valid {
            return Err(StoreError::Invalid);
        }
    }
    let native_id = identity(batch, obs);
    let digest = observation_digest(obs);
    let previous: Option<(String, IdentityDigest, String)> = conn.prepare_cached("SELECT event_id,sanitized_metrics_digest,observation_id FROM event_observations WHERE source_id=?1 AND source_event_digest=?2")?.query_row(
        params![origin.source, native_id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    let alias_id: Option<String> = match obs.logical_alias {
        Some(alias) => conn.prepare_cached("SELECT event_id FROM event_aliases WHERE scope_id=?1 AND host_id=?2 AND namespace=?3 AND logical_event_digest=?4")?.query_row(
            params![origin.scope,origin.host,obs.kind.key(),alias], |r| r.get(0)).optional()?,
        None => None,
    };
    let mut merged_candidate = None;
    if let Some((old_id, old_digest, observation_id)) = &previous {
        if let Some(target) = alias_id.as_ref().filter(|target| *target != old_id) {
            let has_identity: bool = conn
                .prepare_cached("SELECT EXISTS(SELECT 1 FROM event_aliases WHERE event_id=?1)")?
                .query_row([old_id], |r| r.get(0))?;
            let old = read_event(conn, old_id, origin)?;
            if has_identity || old.kind != obs.kind.key() {
                return Err(StoreError::Conflict);
            }
            // A later complete observation identified an earlier unaliased event.
            // The database checks immutable scope, host and event kind on this rebind.
            conn.prepare_cached("UPDATE event_observations SET event_id=?1 WHERE event_id=?2")?
                .execute(params![target, old_id])?;
            conn.prepare_cached("DELETE FROM usage_events WHERE event_id=?1")?
                .execute([old_id])?;
            merged_candidate = Some(old);
        }
        if old_digest == &digest {
            return Ok(());
        }
        let already_seen: bool = conn
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM event_observation_revisions
            WHERE observation_id=?1 AND sanitized_metrics_digest=?2)",
            )?
            .query_row(params![observation_id, digest], |r| r.get(0))?;
        if already_seen {
            return Ok(());
        }
    }
    let existing = alias_id.or_else(|| previous.map(|(id, _, _)| id));
    // IDs in order of creation land next to each other in the indexes. Random ones
    // would rewrite pages all over the file in every batch of a long import.
    let id = existing
        .clone()
        .unwrap_or_else(|| Uuid::now_v7().to_string());
    // Generation rollover can re-expose old bytes without proving record identity.
    // A secondary source only joins the counted view once matched to an authoritative event.
    let uncertain = obs.coverage == Overlap::PossiblyDuplicated
        || (obs.logical_alias.is_none()
            && batch.next.generation > 0
            && matches!(obs.identity, SourceIdentity::Record { .. }));
    let mut quality = usage.quality.as_str().to_owned();
    let mut unresolved = uncertain;
    let mut winner = incoming;
    let mut changed = true;
    if existing.is_some() {
        let old = read_event(conn, &id, origin)?;
        if old.kind != obs.kind.key() {
            return Err(StoreError::Conflict);
        }
        let mut conflict = old.quality == "conflict"
            || quality == "conflict"
            || conflicts_with_complete_history(conn, &id, &winner, merged_candidate.is_some())?;
        for candidate in merged_candidate.iter().chain([&old]) {
            conflict |= candidate.quality == "conflict";
            if candidate.value.rank() >= winner.rank() {
                winner = candidate.value.clone();
                quality = candidate.quality.clone();
            }
            unresolved &= candidate.unresolved;
        }
        if conflict {
            quality = "conflict".to_owned();
        }
        changed = winner != old.value || quality != old.quality || unresolved != old.unresolved;
    }
    if changed {
        write_canonical(conn, &id, origin, obs, &winner, &quality, unresolved)?;
        // Derived costs cascade from energy estimates. No stale calculation survives a revision.
        conn.prepare_cached("DELETE FROM energy_estimates WHERE event_id=?1")?
            .execute([&id])?;
    }
    if let Some(alias) = obs.logical_alias {
        conn.prepare_cached("INSERT INTO event_aliases(scope_id,host_id,namespace,logical_event_digest,event_id)
            VALUES (?1,?2,?3,?4,?5) ON CONFLICT(scope_id,host_id,namespace,logical_event_digest) DO NOTHING")?.execute(
            params![origin.scope,origin.host,obs.kind.key(),alias,id])?;
    }
    let raw = obs.reported;
    let mask = reported_values(raw)
        .iter()
        .enumerate()
        .fold(0i64, |mask, (i, n)| mask | (i64::from(n.is_some()) << i));
    conn.prepare_cached("INSERT INTO event_observations(observation_id,event_id,source_id,source_event_digest,revision,observed_at_ms,
            adapter_version,semantics_key,field_presence_mask,sanitized_metrics_digest,provider_input,provider_output,
            provider_cache_read,provider_cache_write,provider_cache_write_5m,provider_cache_write_1h,provider_reasoning,provider_total,outcome)
         VALUES (?1,?2,?3,?4,1,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)
         ON CONFLICT(source_id,source_event_digest) DO UPDATE SET revision=revision+1,
           observed_at_ms=excluded.observed_at_ms,adapter_version=excluded.adapter_version,
           semantics_key=excluded.semantics_key,field_presence_mask=excluded.field_presence_mask,
           sanitized_metrics_digest=excluded.sanitized_metrics_digest,provider_input=excluded.provider_input,
           provider_output=excluded.provider_output,provider_cache_read=excluded.provider_cache_read,
           provider_cache_write=excluded.provider_cache_write,provider_cache_write_5m=excluded.provider_cache_write_5m,
           provider_cache_write_1h=excluded.provider_cache_write_1h,provider_reasoning=excluded.provider_reasoning,
           provider_total=excluded.provider_total,outcome=excluded.outcome")?.execute(
        params![Uuid::now_v7().to_string(),id,origin.source,native_id,obs.observed_at_ms,origin.adapter,
                obs.semantics.as_str(),mask,digest,raw.input,raw.output,raw.cache_read,raw.cache_write,
                raw.cache_write_5m,raw.cache_write_1h,raw.reasoning,raw.total,obs.outcome.key()],
    )?;
    Ok(())
}

fn write_canonical(
    conn: &Connection,
    id: &str,
    origin: &Origin,
    obs: &UsageObservation,
    event: &Canonical,
    quality: &str,
    unresolved: bool,
) -> Result<(), StoreError> {
    let m = &event.metrics;
    conn.prepare_cached("INSERT INTO usage_events(event_id,scope_id,host_id,model_id,project_id,event_at_ms,observed_at_ms,
           event_kind,outcome,normalization_version,input_total,input_uncached,cache_read,cache_write,
           cache_write_5m,cache_write_1h,output_total,reasoning,provider_reported_total,normalized_total,
           total_duration_ns,load_duration_ns,prompt_eval_duration_ns,output_eval_duration_ns,quality,unresolved_overlap,
           revision,created_at_ms,updated_at_ms)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,1,?7,?7)
         ON CONFLICT(event_id) DO UPDATE SET model_id=excluded.model_id,project_id=excluded.project_id,
           event_at_ms=excluded.event_at_ms,observed_at_ms=MIN(observed_at_ms,excluded.observed_at_ms),
           outcome=excluded.outcome,normalization_version=excluded.normalization_version,
           input_total=excluded.input_total,input_uncached=excluded.input_uncached,cache_read=excluded.cache_read,
           cache_write=excluded.cache_write,cache_write_5m=excluded.cache_write_5m,cache_write_1h=excluded.cache_write_1h,
           output_total=excluded.output_total,reasoning=excluded.reasoning,provider_reported_total=excluded.provider_reported_total,
           normalized_total=excluded.normalized_total,total_duration_ns=excluded.total_duration_ns,
           load_duration_ns=excluded.load_duration_ns,prompt_eval_duration_ns=excluded.prompt_eval_duration_ns,
           output_eval_duration_ns=excluded.output_eval_duration_ns,quality=excluded.quality,
           unresolved_overlap=excluded.unresolved_overlap,revision=revision+1,updated_at_ms=MAX(updated_at_ms,excluded.updated_at_ms)")?.execute(
        params![id,origin.scope,origin.host,event.model,event.project,event.event_at,obs.observed_at_ms,
            obs.kind.key(),event.outcome,event.semantics,m[0],m[1],m[2],m[3],m[4],m[5],m[6],m[7],m[8],
            m[9],m[10],m[11],m[12],m[13],quality,unresolved],
    )?;
    Ok(())
}

#[derive(Clone, Copy, Debug)]
pub enum TimeSelection {
    All,
    Unknown,
    /// UTC half-open boundaries supplied by the caller, including its chosen timezone's DST rules.
    Between {
        start_ms: i64,
        end_ms: i64,
    },
}

#[derive(Clone, Copy, Debug)]
pub enum ModelSelection {
    Any,
    Unknown,
    Known(Uuid),
}

#[derive(Clone, Copy, Debug)]
pub struct UsageQuery {
    pub scope: Uuid,
    pub host: Uuid,
    pub model: ModelSelection,
    pub time: TimeSelection,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetricTotal {
    /// The sum of known values. Unknown observations are counted separately.
    pub known_sum: Option<i128>,
    pub unknown_events: usize,
}

impl MetricTotal {
    fn add(&mut self, value: Option<i64>) {
        match value {
            Some(value) => *self.known_sum.get_or_insert(0) += i128::from(value),
            None => self.unknown_events += 1,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageSummary {
    pub canonical_events: usize,
    pub conflicted_events: usize,
    pub unresolved_overlap: usize,
    pub included_events: usize,
    pub incomplete_events: usize,
    pub input: MetricTotal,
    pub output: MetricTotal,
    pub cache_read: MetricTotal,
    pub cache_write: MetricTotal,
    pub reasoning: MetricTotal,
    pub total: MetricTotal,
}

const SELECTION: &str = "WHERE scope_id=?1 AND host_id=?2 AND (?3 OR model_id IS ?4)
 AND (?5 OR (?6 AND event_at_ms IS NULL) OR (event_at_ms>=?7 AND event_at_ms<?8))";

impl UsageQuery {
    fn params(self) -> Result<[rusqlite::types::Value; 8], StoreError> {
        use rusqlite::types::Value;
        let model = match self.model {
            ModelSelection::Known(id) => Some(id.to_string()),
            _ => None,
        };
        let (start, end) = match self.time {
            TimeSelection::Between { start_ms, end_ms } if end_ms > start_ms => {
                (Some(start_ms), Some(end_ms))
            }
            TimeSelection::Between { .. } => return Err(StoreError::Invalid),
            _ => (None, None),
        };
        Ok([
            Value::Text(self.scope.to_string()),
            Value::Text(self.host.to_string()),
            Value::Integer(i64::from(matches!(self.model, ModelSelection::Any))),
            model.into(),
            Value::Integer(i64::from(matches!(self.time, TimeSelection::All))),
            Value::Integer(i64::from(matches!(self.time, TimeSelection::Unknown))),
            start.into(),
            end.into(),
        ])
    }
}

/// Add one event, selected as quality, overlap, outcome and the six counters.
/// Conflicted and unresolved events are counted and stay out of every sum.
/// Returns whether the event is part of the sums.
fn scan_event(row: &rusqlite::Row<'_>, result: &mut UsageSummary) -> Result<bool, StoreError> {
    result.canonical_events += 1;
    let quality: String = row.get(0)?;
    let overlap: bool = row.get(1)?;
    result.conflicted_events += usize::from(quality == "conflict");
    result.unresolved_overlap += usize::from(overlap);
    if quality == "conflict" || overlap {
        return Ok(false);
    }
    result.included_events += 1;
    let outcome: String = row.get(2)?;
    result.incomplete_events += usize::from(outcome != "complete" || quality == "partial");
    result.input.add(row.get(3)?);
    result.output.add(row.get(4)?);
    result.cache_read.add(row.get(5)?);
    result.cache_write.add(row.get(6)?);
    result.reasoning.add(row.get(7)?);
    result.total.add(row.get(8)?);
    Ok(true)
}

impl Store {
    pub fn usage_summary(&self, query: UsageQuery) -> Result<UsageSummary, StoreError> {
        // Accumulate in i128: an INTEGER SUM can overflow for multiple valid i64 observations.
        // A single statement provides a consistent snapshot during concurrent writes.
        let mut statement = self.conn.prepare_cached(&format!(
            "SELECT quality,unresolved_overlap,outcome,input_total,output_total,cache_read,cache_write,reasoning,normalized_total
             FROM usage_events {SELECTION}"))?;
        let mut rows = statement.query(rusqlite::params_from_iter(query.params()?))?;
        let mut result = UsageSummary::default();
        while let Some(row) = rows.next()? {
            scan_event(row, &mut result)?;
        }
        Ok(result)
    }

    /// Delete canonical rows and their dependent observations and estimates in one write.
    /// High-water cursors remain, so the next normal collection resumes after deleted history.
    pub fn delete_usage_history(&mut self, query: UsageQuery) -> Result<usize, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rows = tx.execute(
            &format!("DELETE FROM usage_events {SELECTION}"),
            rusqlite::params_from_iter(query.params()?),
        )?;
        tx.commit()?;
        Ok(rows)
    }
}

/// Provider-reported account totals have their own unit and identity. They never
/// enter the canonical request-event query, even when the windows overlap.
#[derive(Clone, Copy, Debug)]
pub enum AccountMetric {
    InputTokens,
    OutputTokens,
    TotalTokens,
    Requests,
}

impl AccountMetric {
    fn key(self) -> &'static str {
        match self {
            Self::InputTokens => "input_tokens",
            Self::OutputTokens => "output_tokens",
            Self::TotalTokens => "total_tokens",
            Self::Requests => "requests",
        }
    }
    fn unit(self) -> &'static str {
        match self {
            Self::Requests => "requests",
            _ => "tokens",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct AccountBucketKey {
    pub source: Uuid,
    pub metric: AccountMetric,
    pub start_ms: i64,
    pub end_ms: i64,
    pub model: Option<Uuid>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountBucket {
    pub quantity: i64,
    pub observed_at_ms: i64,
    pub revision: i64,
}

fn account_bucket(
    conn: &Connection,
    key: AccountBucketKey,
) -> Result<Option<AccountBucket>, StoreError> {
    if key.start_ms >= key.end_ms {
        return Err(StoreError::Invalid);
    }
    Ok(conn
        .query_row(
            "SELECT quantity,observed_at_ms,revision FROM account_usage_buckets
        WHERE source_id=?1 AND metric_key=?2 AND window_start_ms=?3 AND window_end_ms=?4
          AND dimension_key=coalesce(?5,'total')",
            params![
                key.source.to_string(),
                key.metric.key(),
                key.start_ms,
                key.end_ms,
                key.model.map(|m| m.to_string())
            ],
            |r| {
                Ok(AccountBucket {
                    quantity: r.get(0)?,
                    observed_at_ms: r.get(1)?,
                    revision: r.get(2)?,
                })
            },
        )
        .optional()?)
}

impl Store {
    pub fn account_bucket(
        &self,
        key: AccountBucketKey,
    ) -> Result<Option<AccountBucket>, StoreError> {
        account_bucket(&self.conn, key)
    }

    /// Accept newer provider observations of this same bucket. Out-of-order or
    /// simultaneous contradictory updates cannot replace a more recent report.
    pub fn record_account_bucket(
        &mut self,
        key: AccountBucketKey,
        quantity: i64,
        observed_at_ms: i64,
    ) -> Result<AccountBucket, StoreError> {
        if quantity < 0 {
            return Err(StoreError::Invalid);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let source = key.source.to_string();
        let active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM collection_sources WHERE source_id=?1
            AND enabled=1 AND consented_at_ms IS NOT NULL AND coverage_kind='account_summary')",
            [&source],
            |r| r.get(0),
        )?;
        if !active {
            return Err(StoreError::Invalid);
        }
        let mut revision = 1;
        if let Some(old) = account_bucket(&tx, key)? {
            if observed_at_ms <= old.observed_at_ms {
                return if quantity == old.quantity {
                    Ok(old)
                } else {
                    Err(StoreError::Conflict)
                };
            }
            revision = old
                .revision
                .checked_add(i64::from(quantity != old.quantity))
                .ok_or(StoreError::Invalid)?;
        }
        tx.execute("INSERT INTO account_usage_buckets(bucket_id,source_id,metric_key,window_start_ms,window_end_ms,
             model_id,dimension_key,quantity,unit,observed_at_ms,revision)
             VALUES(?1,?2,?3,?4,?5,?6,coalesce(?6,'total'),?7,?8,?9,?10)
             ON CONFLICT(source_id,metric_key,window_start_ms,window_end_ms,dimension_key)
             DO UPDATE SET quantity=excluded.quantity,observed_at_ms=excluded.observed_at_ms,revision=excluded.revision",
            params![Uuid::new_v4().to_string(),source,key.metric.key(),key.start_ms,key.end_ms,
                key.model.map(|m|m.to_string()),quantity,key.metric.unit(),observed_at_ms,revision])?;
        tx.commit()?;
        Ok(AccountBucket {
            quantity,
            observed_at_ms,
            revision,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{
        Coverage, Provider, ScopeKind, SourceKind, SourceRegistration, scoped_identity,
    };

    fn id(i: u128) -> Uuid {
        Uuid::from_u128(i)
    }

    fn register(store: &mut Store, source: u128, scope: u128, host: u128, coverage: Coverage) {
        store
            .register_source(&SourceRegistration {
                id: id(source),
                scope: id(scope),
                host: id(host),
                provider: Provider::Codex,
                scope_kind: ScopeKind::VerifiedAccount,
                kind: SourceKind::Log,
                coverage,
                consented_at_ms: 10,
                adapter_version: 1,
            })
            .unwrap();
    }

    fn store() -> Store {
        let mut store = Store::in_memory().unwrap();
        register(&mut store, 1, 10, 20, Coverage::RequestEvents);
        store
    }

    fn observation() -> UsageObservation {
        UsageObservation {
            identity: SourceIdentity::Native([8; 32]),
            record_end_offset: 10,
            logical_alias: Some([7; 32]),
            coverage: Overlap::Authoritative,
            kind: EventKind::TurnDelta,
            outcome: Outcome::Complete,
            model: None,
            project: None,
            event_at_ms: Some(10),
            observed_at_ms: 11,
            reported: ReportedUsage {
                input: Some(100),
                output: Some(30),
                cache_read: Some(20),
                reasoning: Some(10),
                ..Default::default()
            },
            semantics: UsageSemantics::CodexV1,
            durations: UsageDurations::default(),
        }
    }

    fn batch(source: u128, expected: i64, obs: UsageObservation) -> IngestBatch {
        IngestBatch {
            source: id(source),
            stream: [5; 32],
            expected_version: expected,
            next: StreamCheckpoint {
                generation: 0,
                committed_offset: obs.record_end_offset,
                parser_version: 1,
                ..Default::default()
            },
            committed_at_ms: obs.observed_at_ms,
            observations: vec![obs],
        }
    }

    fn all() -> UsageQuery {
        UsageQuery {
            scope: id(10),
            host: id(20),
            model: ModelSelection::Any,
            time: TimeSelection::All,
        }
    }

    fn integer(store: &Store, sql: &str) -> i64 {
        store.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn replay_requires_current_cursor_and_does_not_repeat_or_revise_event() {
        let mut db = store();
        let first = batch(1, 0, observation());
        assert_eq!(db.ingest(&first), Ok(1));
        let canonical = db.event_for_observation(id(1), &[8; 32]).unwrap().unwrap();
        assert_eq!(canonical.revision, 1);
        assert_eq!(db.event_for_observation(id(2), &[8; 32]).unwrap(), None);
        assert_eq!(db.ingest(&first), Err(StoreError::Conflict));
        let mut repeat = observation();
        repeat.record_end_offset = 20;
        repeat.observed_at_ms = 99;
        assert_eq!(db.ingest(&batch(1, 1, repeat)), Ok(2));
        assert_eq!(
            db.event_for_observation(id(1), &[8; 32]).unwrap(),
            Some(canonical)
        );
        assert_eq!(integer(&db, "SELECT revision FROM event_observations"), 1);
        assert_eq!(integer(&db, "SELECT revision FROM usage_events"), 1);
        assert_eq!(db.usage_summary(all()).unwrap().total.known_sum, Some(130));
    }

    #[test]
    fn aliases_merge_across_sources_and_unresolved_secondary_rows_do_not_add() {
        let mut db = store();
        register(&mut db, 2, 10, 20, Coverage::RequestEvents);
        db.ingest(&batch(1, 0, observation())).unwrap();
        let mut second = observation();
        second.coverage = Overlap::PossiblyDuplicated;
        db.ingest(&batch(2, 0, second.clone())).unwrap();
        assert_eq!(integer(&db, "SELECT COUNT(*) FROM event_observations"), 2);
        second.identity = SourceIdentity::Record { ordinal: 0 };
        second.logical_alias = None;
        second.record_end_offset = 20;
        db.ingest(&batch(2, 1, second)).unwrap();
        let totals = db.usage_summary(all()).unwrap();
        assert_eq!(
            (
                totals.canonical_events,
                totals.unresolved_overlap,
                totals.total.known_sum
            ),
            (2, 1, Some(130))
        );
    }

    #[test]
    fn complete_replaces_partial_and_complete_disagreement_invalidates_energy() {
        let mut db = store();
        let mut obs = observation();
        obs.reported.output = None;
        obs.outcome = Outcome::Partial;
        db.ingest(&batch(1, 0, obs)).unwrap();
        let partial = db.usage_summary(all()).unwrap();
        assert_eq!(
            (
                partial.total.unknown_events,
                partial.input.known_sum,
                partial.incomplete_events
            ),
            (1, Some(100), 1)
        );
        let mut full = observation();
        full.record_end_offset = 20;
        db.ingest(&batch(1, 1, full.clone())).unwrap();
        assert_eq!(integer(&db, "SELECT revision FROM usage_events"), 2);
        use crate::energy::records::{EnergyEstimate, EnergyMethodKind, EnergySource, EnergyValue};
        let event = db.event_for_observation(id(1), &[8; 32]).unwrap().unwrap();
        db.register_energy_method(id(91), id(92), 1, EnergyMethodKind::UserAssumption)
            .unwrap();
        let estimate = EnergyEstimate {
            id: id(93),
            identity: [93; 32],
            method: id(91),
            source: EnergySource::Cloud {
                event,
                scope: id(10),
            },
            start_ms: Some(30),
            end_ms: None,
            value: EnergyValue::Range {
                low_uwh: 10,
                high_uwh: 20,
            },
            partial: false,
            covered_ns: None,
            requested_ns: None,
            revision: 1,
            calculated_at_ms: 30,
        };
        db.store_energy_estimate(&estimate).unwrap();
        full.record_end_offset = 30;
        full.reported.input = Some(200);
        db.ingest(&batch(1, 2, full)).unwrap();
        let summary = db.usage_summary(all()).unwrap();
        assert_eq!(
            (
                summary.canonical_events,
                summary.conflicted_events,
                summary.total.known_sum
            ),
            (1, 1, None)
        );
        assert_eq!(integer(&db, "SELECT revision FROM usage_events"), 3);
        assert_eq!(integer(&db, "SELECT COUNT(*) FROM energy_estimates"), 0);
        assert_eq!(
            db.store_energy_estimate(&estimate),
            Err(StoreError::Conflict)
        );
        let revised = db.event_for_observation(id(1), &[8; 32]).unwrap().unwrap();
        assert_eq!(
            db.store_energy_estimate(&EnergyEstimate {
                source: EnergySource::Cloud {
                    event: revised,
                    scope: id(10)
                },
                ..estimate
            }),
            Err(StoreError::Conflict)
        );
    }

    #[test]
    fn failed_cursor_write_rolls_back_all_events_aliases_and_state() {
        let mut db = store();
        db.conn
            .execute_batch(
                "CREATE TEMP TRIGGER injected_failure BEFORE INSERT ON ingest_cursors
          BEGIN SELECT RAISE(ABORT,'synthetic'); END;",
            )
            .unwrap();
        assert_eq!(
            db.ingest(&batch(1, 0, observation())),
            Err(StoreError::Invalid)
        );
        for table in [
            "usage_events",
            "event_observations",
            "event_aliases",
            "ingest_cursors",
            "collector_state",
        ] {
            assert_eq!(integer(&db, &format!("SELECT COUNT(*) FROM {table}")), 0);
        }
        db.conn
            .execute_batch("DROP TRIGGER injected_failure")
            .unwrap();
        assert_eq!(db.ingest(&batch(1, 0, observation())), Ok(1));
    }

    #[test]
    fn rotation_and_reparse_do_not_silently_add_ambiguous_records() {
        let mut db = store();
        let mut obs = observation();
        obs.identity = SourceIdentity::Record { ordinal: 0 };
        obs.logical_alias = None;
        db.ingest(&batch(1, 0, obs.clone())).unwrap();
        let mut rotated = batch(1, 1, obs);
        rotated.next.parser_version = 2;
        assert_eq!(db.ingest(&rotated), Err(StoreError::Conflict));
        rotated.next.generation = 1;
        rotated.next.counter_epoch = Some(1);
        rotated.next.cumulative_input = Some(100);
        assert_eq!(db.ingest(&rotated), Ok(2));
        assert_eq!(
            db.cursor(id(1), &[5; 32]).unwrap().unwrap().checkpoint,
            rotated.next
        );
        let result = db.usage_summary(all()).unwrap();
        assert_eq!(
            (result.unresolved_overlap, result.total.known_sum),
            (1, Some(130))
        );
    }

    #[test]
    fn summaries_respect_scope_host_unknown_time_and_half_open_dst_days() {
        let mut db = store();
        register(&mut db, 2, 11, 20, Coverage::RequestEvents);
        register(&mut db, 3, 10, 21, Coverage::RequestEvents);
        register(&mut db, 4, 10, 20, Coverage::AccountSummary);
        db.ingest(&batch(2, 0, observation())).unwrap();
        db.ingest(&batch(3, 0, observation())).unwrap();
        assert_eq!(
            db.ingest(&batch(4, 0, observation())),
            Err(StoreError::Invalid)
        );
        let key = AccountBucketKey {
            source: id(4),
            metric: AccountMetric::TotalTokens,
            start_ms: 0,
            end_ms: 42,
            model: None,
        };
        db.record_account_bucket(key, 678, 42).unwrap();
        // America/Chicago's spring-forward and fall-back midnight boundaries in 2025.
        let days = [
            (1741500000000, 1741582800000),
            (1762059600000, 1762149600000),
        ];
        assert_eq!(days[0].1 - days[0].0, 23 * 3_600_000);
        assert_eq!(days[1].1 - days[1].0, 25 * 3_600_000);
        let mut version = 0;
        for (start, end) in days {
            for at in [start - 1, start, end - 1, end] {
                let mut obs = observation();
                obs.event_at_ms = Some(at);
                obs.logical_alias = None;
                obs.identity = SourceIdentity::Record { ordinal: 0 };
                obs.record_end_offset = (version + 1) * 10;
                version = db.ingest(&batch(1, version, obs)).unwrap();
            }
            let result = db
                .usage_summary(UsageQuery {
                    model: ModelSelection::Unknown,
                    time: TimeSelection::Between {
                        start_ms: start,
                        end_ms: end,
                    },
                    ..all()
                })
                .unwrap();
            assert_eq!(
                (result.canonical_events, result.total.known_sum),
                (2, Some(260))
            );
        }
        let mut unknown = observation();
        unknown.event_at_ms = None;
        unknown.reported.output = None;
        unknown.record_end_offset = (version + 1) * 10;
        db.ingest(&batch(1, version, unknown)).unwrap();
        let result = db
            .usage_summary(UsageQuery {
                time: TimeSelection::Unknown,
                ..all()
            })
            .unwrap();
        assert_eq!(
            (
                result.canonical_events,
                result.total.known_sum,
                result.total.unknown_events
            ),
            (1, None, 1)
        );
        assert_eq!(db.usage_summary(all()).unwrap().canonical_events, 9);
        assert_eq!(
            db.usage_summary(UsageQuery {
                model: ModelSelection::Known(id(600)),
                ..all()
            })
            .unwrap()
            .canonical_events,
            0
        );
    }

    #[test]
    fn history_delete_cascades_and_keeps_cursor_across_restart() {
        let path = std::env::temp_dir().join(format!("tokenmeter-usage-{}.sqlite", Uuid::new_v4()));
        let mut db = Store::open(&path).unwrap();
        register(&mut db, 1, 10, 20, Coverage::RequestEvents);
        let canary = b"synthetic-private-locator-only";
        let stream = scoped_identity(&[3; 32], id(1), &[canary]);
        let mut input = batch(1, 0, observation());
        input.stream = stream;
        db.ingest(&input).unwrap();
        for file in [&path, &path.with_extension("sqlite-wal")] {
            let bytes = std::fs::read(file).unwrap();
            assert!(!bytes.windows(canary.len()).any(|window| window == canary));
        }
        assert_eq!(
            db.set_source_consent(id(1), id(11), None),
            Err(StoreError::Conflict)
        );
        db.set_source_consent(id(1), id(10), None).unwrap();
        assert_eq!(db.delete_usage_history(all()), Ok(1));
        for table in ["usage_events", "event_observations", "event_aliases"] {
            assert_eq!(integer(&db, &format!("SELECT COUNT(*) FROM {table}")), 0);
        }
        drop(db);
        let mut db = Store::open(&path).unwrap();
        assert_eq!(db.cursor(id(1), &stream).unwrap().unwrap().state_version, 1);
        assert_eq!(db.ingest(&input), Err(StoreError::Invalid));
        assert_eq!(
            db.set_source_consent(id(1), id(10), Some(3)),
            Err(StoreError::Conflict)
        );
        db.set_source_consent(id(1), id(10), Some(11)).unwrap();
        assert_eq!(db.ingest(&input), Err(StoreError::Conflict));
        input.expected_version = 1;
        assert_eq!(db.ingest(&input), Err(StoreError::Invalid));
        assert_eq!(db.usage_summary(all()).unwrap().total.known_sum, None);
        drop(db);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn account_bucket_revisions_record_source_and_order_without_counting_requests() {
        let mut db = store();
        register(&mut db, 2, 10, 20, Coverage::AccountSummary);
        let key = AccountBucketKey {
            source: id(2),
            metric: AccountMetric::TotalTokens,
            start_ms: 0,
            end_ms: 42,
            model: None,
        };
        let first = db.record_account_bucket(key, 500, 50).unwrap();
        assert_eq!(db.record_account_bucket(key, 500, 50), Ok(first));
        assert_eq!(
            db.record_account_bucket(key, 600, 50),
            Err(StoreError::Conflict)
        );
        let seen = db.record_account_bucket(key, 500, 60).unwrap();
        assert_eq!(seen.revision, 1);
        assert_eq!(
            db.record_account_bucket(key, 600, 59),
            Err(StoreError::Conflict)
        );
        let revised = db.record_account_bucket(key, 600, 70).unwrap();
        assert_eq!(revised.revision, 2);
        assert_eq!(db.account_bucket(key), Ok(Some(revised)));
        assert_eq!(db.usage_summary(all()).unwrap().total.known_sum, None);
        assert_eq!(
            db.record_account_bucket(
                AccountBucketKey {
                    source: id(1),
                    ..key
                },
                600,
                80
            ),
            Err(StoreError::Invalid)
        );
    }

    #[test]
    fn older_observation_versions_remain_explainable_after_downgrade_and_replay() {
        let mut db = store();
        let full = observation();
        let mut partial = full.clone();
        partial.reported.output = None;
        partial.outcome = Outcome::Partial;
        for (i, mut obs) in [full.clone(), partial, full].into_iter().enumerate() {
            obs.record_end_offset = (i as i64 + 1) * 10;
            db.ingest(&batch(1, i as i64, obs)).unwrap();
        }
        assert_eq!(integer(&db, "SELECT revision FROM usage_events"), 1);
        assert_eq!(integer(&db, "SELECT revision FROM event_observations"), 2);
        assert_eq!(
            integer(
                &db,
                "SELECT provider_output FROM event_observation_revisions WHERE revision=1"
            ),
            30
        );
        assert_eq!(db.usage_summary(all()).unwrap().total.known_sum, Some(130));
        db.delete_usage_history(all()).unwrap();
        assert_eq!(
            integer(&db, "SELECT COUNT(*) FROM event_observation_revisions"),
            0
        );
    }

    #[test]
    fn late_trustworthy_alias_coalesces_previous_unresolved_event_and_its_history() {
        let mut db = store();
        register(&mut db, 2, 10, 20, Coverage::RequestEvents);
        db.ingest(&batch(1, 0, observation())).unwrap();
        let mut secondary = observation();
        secondary.logical_alias = None;
        secondary.coverage = Overlap::PossiblyDuplicated;
        secondary.outcome = Outcome::Partial;
        secondary.reported.reasoning = None;
        db.ingest(&batch(2, 0, secondary.clone())).unwrap();
        assert_eq!(db.usage_summary(all()).unwrap().unresolved_overlap, 1);
        secondary.logical_alias = Some([7; 32]);
        secondary.record_end_offset = 20;
        db.ingest(&batch(2, 1, secondary)).unwrap();
        let result = db.usage_summary(all()).unwrap();
        assert_eq!(
            (
                result.canonical_events,
                result.unresolved_overlap,
                result.total.known_sum
            ),
            (1, 0, Some(130))
        );
        assert_eq!(integer(&db, "SELECT COUNT(*) FROM event_observations"), 2);
        assert_eq!(
            integer(&db, "SELECT COUNT(*) FROM event_observation_revisions"),
            1
        );
    }

    #[test]
    fn conflicting_complete_fields_on_nonwinning_observations_are_surfaced_in_any_order() {
        for order in [[1, 2, 3], [3, 1, 2]] {
            let mut db = store();
            register(&mut db, 2, 10, 20, Coverage::RequestEvents);
            register(&mut db, 3, 10, 20, Coverage::RequestEvents);
            for i in order {
                let mut obs = observation();
                if i == 1 {
                    obs.reported.reasoning = None;
                    obs.durations.total_duration_ns = Some(10);
                    obs.durations.load_duration_ns = Some(1);
                } else {
                    obs.reported.cache_read = None;
                    obs.reported.reasoning = Some(i as i64);
                }
                db.ingest(&batch(i, 0, obs)).unwrap();
            }
            assert_eq!(db.usage_summary(all()).unwrap().conflicted_events, 1);
        }
    }

    #[test]
    fn two_writers_with_the_same_cursor_version_commit_once() {
        use std::sync::{Arc, Barrier};
        use std::thread;
        let path =
            std::env::temp_dir().join(format!("tokenmeter-cursor-{}.sqlite", Uuid::new_v4()));
        let mut first = Store::open(&path).unwrap();
        register(&mut first, 1, 10, 20, Coverage::RequestEvents);
        let second = Store::open(&path).unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let writers = [first, second].map(|mut db| {
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                db.ingest(&batch(1, 0, observation()))
            })
        });
        let results = writers.map(|writer| writer.join().unwrap());
        assert!(results.contains(&Ok(1)) && results.contains(&Err(StoreError::Conflict)));
        let db = Store::open(&path).unwrap();
        assert_eq!(db.usage_summary(all()).unwrap().total.known_sum, Some(130));
        drop(db);
        std::fs::remove_file(path).unwrap();
    }
}
