//! Versioned mappings of allowlisted numeric observations. A mapping describes
//! verified *semantics*, never a guess based on a provider name or a version range.

use std::num::NonZeroU16;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::quota::{QuotaSnapshot, QuotaUnit};
use crate::storage::{Coverage, Provider, SourceKind, SourceRegistration};
use crate::usage_store::{IdentityDigest, IngestBatch, StoredCursor};

mod registry;
pub use registry::RegistryLabel;
use serde::{Serialize, Serializer};

/// Only numbers that an adapter can pass across the normalization boundary.
/// Input and output retain the reporting source's meaning in this struct.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReportedUsage {
    pub input: Option<i64>,
    pub output: Option<i64>,
    pub cache_read: Option<i64>,
    pub cache_write: Option<i64>,
    pub cache_write_5m: Option<i64>,
    pub cache_write_1h: Option<i64>,
    pub reasoning: Option<i64>,
    pub total: Option<i64>,
}

/// Sanitized IPC/export shape. JS receives decimal strings at every magnitude.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenCounts {
    #[serde(serialize_with = "decimal")]
    pub input_total: Option<i64>,
    #[serde(serialize_with = "decimal")]
    pub input_uncached: Option<i64>,
    #[serde(serialize_with = "decimal")]
    pub cache_read: Option<i64>,
    #[serde(serialize_with = "decimal")]
    pub cache_write: Option<i64>,
    #[serde(serialize_with = "decimal")]
    pub cache_write_5m: Option<i64>,
    #[serde(serialize_with = "decimal")]
    pub cache_write_1h: Option<i64>,
    #[serde(serialize_with = "decimal")]
    pub output_total: Option<i64>,
    #[serde(serialize_with = "decimal")]
    pub reasoning: Option<i64>,
    #[serde(serialize_with = "decimal")]
    pub provider_reported_total: Option<i64>,
    #[serde(serialize_with = "decimal")]
    pub normalized_total: Option<i64>,
}

fn decimal<S: Serializer>(value: &Option<i64>, serializer: S) -> Result<S::Ok, S::Error> {
    value.map(|n| n.to_string()).serialize(serializer)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UsageDurations {
    pub total_duration_ns: Option<i64>,
    pub load_duration_ns: Option<i64>,
    pub prompt_eval_duration_ns: Option<i64>,
    pub output_eval_duration_ns: Option<i64>,
}

impl UsageDurations {
    pub fn validate(self) -> Result<(), NormalizationError> {
        validate_nonnegative(&[
            self.total_duration_ns,
            self.load_duration_ns,
            self.prompt_eval_duration_ns,
            self.output_eval_duration_ns,
        ])
    }

    pub fn output_tokens_per_second(self, counts: &TokenCounts) -> Option<f64> {
        let duration = self
            .output_eval_duration_ns
            .filter(|duration| *duration > 0)?;
        let tokens = counts.output_total.filter(|tokens| *tokens >= 0)?;
        Some(tokens as f64 * 1_000_000_000.0 / duration as f64)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UsageSemantics {
    ClaudeV1,
    CodexV1,
    CodexInputOnlyV1,
    OllamaV1,
    LmStudioV1,
    Unknown,
}

impl UsageSemantics {
    pub const fn provider_key(self) -> Option<&'static str> {
        match self {
            Self::ClaudeV1 => Some("claude_code"),
            Self::CodexV1 | Self::CodexInputOnlyV1 => Some("codex"),
            Self::OllamaV1 => Some("ollama"),
            Self::LmStudioV1 => Some("lm_studio"),
            Self::Unknown => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeV1 => "claude_usage_v1",
            Self::CodexV1 => "codex_inclusive_v1",
            Self::CodexInputOnlyV1 => "codex_input_only_v1",
            Self::OllamaV1 => "ollama_eval_v1",
            Self::LmStudioV1 => "lm_studio_chat_usage_v1",
            Self::Unknown => "unknown",
        }
    }

    /// Exact contract identifiers. A future adapter must first establish its
    /// upstream runtime's semantics before selecting a contract.
    pub fn from_key(key: &str) -> Self {
        [
            Self::ClaudeV1,
            Self::CodexV1,
            Self::CodexInputOnlyV1,
            Self::OllamaV1,
            Self::LmStudioV1,
        ]
        .into_iter()
        .find(|mapping| mapping.as_str() == key)
        .unwrap_or(Self::Unknown)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UsageQuality {
    Derived,
    Partial,
    Conflict,
}

impl UsageQuality {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Derived => "derived",
            Self::Partial => "partial",
            Self::Conflict => "conflict",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NormalizedUsage {
    pub semantics: UsageSemantics,
    pub reported: ReportedUsage,
    pub counts: TokenCounts,
    pub quality: UsageQuality,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NormalizationError {
    Negative,
    Overflow,
    InvalidBreakdown,
}

fn validate_nonnegative(values: &[Option<i64>]) -> Result<(), NormalizationError> {
    if values.iter().flatten().any(|&n| n < 0) {
        return Err(NormalizationError::Negative);
    }
    Ok(())
}

fn sum(left: Option<i64>, right: Option<i64>) -> Result<Option<i64>, NormalizationError> {
    left.zip(right)
        .map(|(a, b)| a.checked_add(b).ok_or(NormalizationError::Overflow))
        .transpose()
}

fn check_subset(subset: Option<i64>, total: Option<i64>) -> Result<(), NormalizationError> {
    if subset.zip(total).is_some_and(|(part, whole)| part > whole) {
        return Err(NormalizationError::InvalidBreakdown);
    }
    Ok(())
}

pub fn normalize(
    semantics: UsageSemantics,
    reported: ReportedUsage,
) -> Result<NormalizedUsage, NormalizationError> {
    validate_nonnegative(&[
        reported.input,
        reported.output,
        reported.cache_read,
        reported.cache_write,
        reported.cache_write_5m,
        reported.cache_write_1h,
        reported.reasoning,
        reported.total,
    ])?;
    let mut counts = TokenCounts {
        provider_reported_total: reported.total,
        ..Default::default()
    };
    match semantics {
        UsageSemantics::ClaudeV1 => {
            counts.input_uncached = reported.input;
            counts.cache_read = reported.cache_read;
            counts.cache_write = reported.cache_write;
            counts.cache_write_5m = reported.cache_write_5m;
            counts.cache_write_1h = reported.cache_write_1h;
            // A single known TTL is already a lower bound on total cache writes.
            check_subset(reported.cache_write_5m, reported.cache_write)?;
            check_subset(reported.cache_write_1h, reported.cache_write)?;
            check_subset(
                sum(reported.cache_write_5m, reported.cache_write_1h)?,
                reported.cache_write,
            )?;
            counts.input_total = sum(
                sum(reported.input, reported.cache_read)?,
                reported.cache_write,
            )?;
            counts.output_total = reported.output;
        }
        UsageSemantics::OllamaV1
        | UsageSemantics::LmStudioV1
        | UsageSemantics::CodexV1
        | UsageSemantics::CodexInputOnlyV1 => {
            counts.input_total = reported.input;
            counts.cache_read = reported.cache_read;
            check_subset(reported.cache_read, reported.input)?;
            // Codex reports cache writes as a further part of input. Without the
            // field, uncached input keeps the meaning it had before writes existed.
            let written = if semantics == UsageSemantics::CodexV1 {
                counts.cache_write = reported.cache_write;
                reported.cache_write.unwrap_or(0)
            } else {
                0
            };
            let cached = sum(reported.cache_read, Some(written))?;
            check_subset(cached.or(Some(written)), reported.input)?;
            counts.input_uncached = reported
                .input
                .zip(cached)
                .map(|(total, cached)| total - cached);
            if semantics != UsageSemantics::CodexInputOnlyV1 {
                counts.output_total = reported.output;
            }
            if matches!(
                semantics,
                UsageSemantics::CodexV1 | UsageSemantics::LmStudioV1
            ) {
                check_subset(reported.reasoning, reported.output)?;
                counts.reasoning = reported.reasoning;
            }
        }
        UsageSemantics::Unknown => {}
    }
    counts.normalized_total = sum(counts.input_total, counts.output_total)?;
    let quality = match (counts.normalized_total, reported.total) {
        (None, _) => UsageQuality::Partial,
        (Some(derived), Some(reported)) if derived != reported => UsageQuality::Conflict,
        _ => UsageQuality::Derived,
    };
    Ok(NormalizedUsage {
        semantics,
        reported,
        counts,
        quality,
    })
}

/// Counters in a Codex checkpoint are cumulative within a single validated
/// epoch. Epoch numbers and record boundaries are metadata supplied by an adapter.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CounterCheckpoint {
    pub epoch: u64,
    pub input: Option<i64>,
    pub output: Option<i64>,
    pub cached: Option<i64>,
    pub reasoning: Option<i64>,
    pub total: Option<i64>,
}

impl CounterCheckpoint {
    fn values(self) -> [Option<i64>; 5] {
        [
            self.input,
            self.output,
            self.cached,
            self.reasoning,
            self.total,
        ]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CounterUpdate {
    Usage(ReportedUsage),
    Baseline,
    Replay,
    Ambiguous,
}

/// Select one delta per observed boundary. On a verified child/replay record,
/// retain the parent counter checkpoint while advancing the input offset.
/// On a baseline/reset, record the new baseline without adding an event.
pub fn codex_counter_update(
    previous: Option<CounterCheckpoint>,
    current: CounterCheckpoint,
    last_event: Option<ReportedUsage>,
    verified_replay: bool,
) -> Result<CounterUpdate, NormalizationError> {
    let now = current.values();
    validate_nonnegative(&now)?;
    if verified_replay {
        return Ok(CounterUpdate::Replay);
    }
    if let Some(delta) = last_event {
        normalize(UsageSemantics::CodexV1, delta)?;
        return Ok(CounterUpdate::Usage(delta));
    }
    let Some(previous) = previous.filter(|previous| previous.epoch == current.epoch) else {
        return Ok(CounterUpdate::Baseline);
    };
    let old = previous.values();
    validate_nonnegative(&old)?;
    let mut delta = [None; 5];
    for ((value, baseline), difference) in now.into_iter().zip(old).zip(&mut delta) {
        if let Some((value, baseline)) = value.zip(baseline) {
            if value < baseline {
                return Ok(CounterUpdate::Baseline);
            }
            *difference = Some(value - baseline);
        }
    }
    if !delta.iter().flatten().any(|&value| value != 0) {
        return Ok(CounterUpdate::Ambiguous);
    }
    let [input, output, cache_read, reasoning, total] = delta;
    let delta = ReportedUsage {
        input,
        output,
        cache_read,
        reasoning,
        total,
        ..Default::default()
    };
    // Monotonic counters can still produce an impossible subset for a delta.
    normalize(UsageSemantics::CodexV1, delta)?;
    Ok(CounterUpdate::Usage(delta))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CollectionState {
    Available,
    Partial,
    Stale,
    NotConfigured,
    Unsupported,
    PermissionDenied,
    RateLimited,
    Offline,
    Error,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CollectorStatus {
    pub state: CollectionState,
    pub last_attempt_ms: Option<i64>,
    pub last_success_ms: Option<i64>,
    pub retry_at_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CollectionLimit {
    ObservedRequestsOnly,
    ActiveSessionOnly,
    NoProviderMeasurementTime,
    AccountAttributionUnverified,
}

pub struct CapabilityDescriptor {
    pub provider: Provider,
    pub adapter_version: u32,
    pub runtime_version: Option<[u32; 3]>,
    pub source_modes: &'static [SourceKind],
    pub coverage: &'static [Coverage],
    pub quota_units: &'static [QuotaUnit],
    pub limits: &'static [CollectionLimit],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CollectorError {
    Canceled,
    InvalidRequest,
    Unsupported,
    PermissionDenied,
    RateLimited { retry_at_ms: Option<i64> },
    Offline,
}

/// Align collector and storage batch ceilings. Source registration records the
/// user's consent and binds the source to its host, provider and account scope.
pub struct CollectionRequest<'a> {
    pub source: &'a SourceRegistration,
    limit: NonZeroU16,
    cancellation: &'a AtomicBool,
}

impl<'a> CollectionRequest<'a> {
    pub fn new(
        source: &'a SourceRegistration,
        limit: u16,
        cancellation: &'a AtomicBool,
    ) -> Result<Self, CollectorError> {
        let limit = NonZeroU16::new(limit)
            .filter(|limit| limit.get() <= 1024)
            .ok_or(CollectorError::InvalidRequest)?;
        Ok(Self {
            source,
            limit,
            cancellation,
        })
    }

    pub fn limit(&self) -> usize {
        usize::from(self.limit.get())
    }

    pub fn check_cancellation(&self) -> Result<(), CollectorError> {
        if self.cancellation.load(Ordering::Relaxed) {
            return Err(CollectorError::Canceled);
        }
        Ok(())
    }
}

pub struct ImportRequest<'a> {
    pub collection: CollectionRequest<'a>,
    pub stream: IdentityDigest,
    pub cursor: Option<&'a StoredCursor>,
}

pub trait ProviderAdapter: Send + Sync {
    fn capabilities(&self) -> CapabilityDescriptor;
    fn status(&self, source: &SourceRegistration) -> Result<CollectorStatus, CollectorError>;
}

pub trait UsageCollector: ProviderAdapter {
    fn collect(&self, request: &ImportRequest<'_>) -> Result<IngestBatch, CollectorError>;
}

pub trait QuotaCollector: ProviderAdapter {
    fn quotas(&self, request: &CollectionRequest<'_>)
    -> Result<Vec<QuotaSnapshot>, CollectorError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordBoundaryError {
    InvalidLimit,
    OversizedRecord,
}

/// Number of bytes safe to checkpoint in a bounded buffer, ending immediately
/// after the last processed newline. Keep unfinished bytes for the next read.
pub fn complete_record_prefix(
    buffer: &[u8],
    max_records: usize,
    max_bytes_per_record: usize,
) -> Result<usize, RecordBoundaryError> {
    if max_records == 0 || max_bytes_per_record == 0 {
        return Err(RecordBoundaryError::InvalidLimit);
    }
    let mut consumed = 0;
    for _ in 0..max_records {
        let rest = &buffer[consumed..];
        match rest
            .iter()
            .take(max_bytes_per_record.saturating_add(1))
            .position(|&byte| byte == b'\n')
        {
            Some(newline) => consumed += newline + 1,
            None if rest.len() > max_bytes_per_record => {
                return Err(RecordBoundaryError::OversizedRecord);
            }
            None => break,
        }
    }
    Ok(consumed)
}
