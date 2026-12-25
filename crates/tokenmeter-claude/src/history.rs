//! Candidate Claude Code JSONL mapping for a user-selected file and exact
//! producer version. This importer has no path discovery or quota interface.
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

use serde::Deserialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokenmeter_core::storage::{
    Coverage, Provider, SourceKind, SourceRegistration, Store, StoreError, scoped_identity,
};
use tokenmeter_core::usage::{ReportedUsage, UsageSemantics, normalize};
use tokenmeter_core::usage_store::{
    EventKind, IngestBatch, Outcome, Overlap, SourceIdentity, StreamCheckpoint, UsageObservation,
};

const PARSER_VERSION: u32 = 1;
const MAX_LINES: usize = 128;
const MAX_LINE_BYTES: usize = 1 << 20;
const MAX_BATCH_BYTES: i64 = 4 << 20;

pub struct HistoryImport<'a> {
    pub source: &'a SourceRegistration,
    pub stream: [u8; 32],
    /// Zero for a new stream. Increment explicitly on confirmed replacement.
    pub generation: i64,
    pub identity_key: &'a [u8; 32],
    pub expected_version: &'a str,
    pub received_at_ms: i64,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct HistoryReport {
    pub complete_lines: usize,
    /// Observations offered for reconciliation, including updates and replays.
    pub observations: usize,
    /// Recognized non-assistant records and records without a usage object.
    pub skipped: usize,
    /// Malformed lines and invalid numeric data omitted from this import.
    pub rejected: usize,
    pub committed_offset: i64,
    pub partial_line: bool,
    pub more: bool,
}

/// Safe, payload-free errors. An unsupported assistant record, rotation
/// mismatch, or oversized line leaves the entire current batch uncommitted.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum HistoryError {
    InvalidSource,
    UnsupportedVersion,
    CheckpointMismatch,
    OversizedRecord,
    Io,
    Storage(StoreError),
}

impl From<StoreError> for HistoryError {
    fn from(value: StoreError) -> Self {
        Self::Storage(value)
    }
}

#[derive(Deserialize)]
struct Header<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    version: Option<&'a str>,
}

#[derive(Deserialize)]
struct Assistant<'a> {
    timestamp: Option<&'a str>,
    #[serde(borrow)]
    message: Message<'a>,
}

#[derive(Deserialize)]
struct Message<'a> {
    role: &'a str,
    id: Option<&'a str>,
    stop_reason: Option<&'a str>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    cache_read_input_tokens: Option<i64>,
    cache_creation_input_tokens: Option<i64>,
    cache_creation: Option<CacheCreation>,
}

#[derive(Deserialize, Default)]
struct CacheCreation {
    ephemeral_5m_input_tokens: Option<i64>,
    ephemeral_1h_input_tokens: Option<i64>,
}

fn numeric_version(version: &str) -> bool {
    let mut parts = version.split('.');
    (0..3).all(|_| {
        parts.next().is_some_and(|p| {
            p.parse::<u32>().is_ok()
                && p.bytes().all(|b| b.is_ascii_digit())
                && (p == "0" || !p.starts_with('0'))
        })
    }) && parts.next().is_none()
}

fn message_id(id: &str) -> bool {
    id.strip_prefix("msg_").is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix.len() <= 120
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    })
}

enum Projection {
    Observed,
    Skip,
    Reject,
}

fn project(
    line: &[u8],
    end: i64,
    request: &HistoryImport<'_>,
    observations: &mut Vec<UsageObservation>,
) -> Result<Projection, HistoryError> {
    // Inspect the header first: non-assistant messages can contain arbitrary
    // structures where an assistant message normally has numeric fields.
    let Ok(header) = serde_json::from_slice::<Header<'_>>(line) else {
        return Ok(Projection::Reject);
    };
    if header.kind != "assistant" {
        return Ok(Projection::Skip);
    }
    if header.version != Some(request.expected_version) {
        return Err(HistoryError::UnsupportedVersion);
    }
    let Ok(record) = serde_json::from_slice::<Assistant<'_>>(line) else {
        return Ok(Projection::Reject);
    };
    if record.message.role != "assistant" {
        return Ok(Projection::Reject);
    }
    let Some(usage) = record.message.usage else {
        return Ok(Projection::Skip);
    };
    let ttl = usage.cache_creation.unwrap_or_default();
    let reported = ReportedUsage {
        input: usage.input_tokens,
        output: usage.output_tokens,
        cache_read: usage.cache_read_input_tokens,
        cache_write: usage.cache_creation_input_tokens,
        cache_write_5m: ttl.ephemeral_5m_input_tokens,
        cache_write_1h: ttl.ephemeral_1h_input_tokens,
        ..Default::default()
    };
    if normalize(UsageSemantics::ClaudeV1, reported).is_err() {
        return Ok(Projection::Reject);
    }
    let event_at_ms = match record.timestamp {
        None => None,
        Some(s) => match OffsetDateTime::parse(s, &Rfc3339) {
            Ok(t) => i64::try_from(t.unix_timestamp_nanos().div_euclid(1_000_000)).ok(),
            Err(_) => return Ok(Projection::Reject),
        },
    };
    let (identity, logical_alias, coverage) = match record.message.id {
        Some(id) if message_id(id) => {
            let fields: &[&[u8]] = &[b"claude-message-v1", id.as_bytes()];
            (
                SourceIdentity::Native(scoped_identity(
                    request.identity_key,
                    request.source.id,
                    fields,
                )),
                Some(scoped_identity(
                    request.identity_key,
                    request.source.scope,
                    fields,
                )),
                Overlap::Authoritative,
            )
        }
        // Without a trusted message ID, different frames (also within the
        // same file) cannot safely be counted as distinct requests.
        _ => (
            SourceIdentity::Record { ordinal: 0 },
            None,
            Overlap::PossiblyDuplicated,
        ),
    };
    let outcome = match record.message.stop_reason {
        Some(
            "end_turn"
            | "max_tokens"
            | "stop_sequence"
            | "tool_use"
            | "pause_turn"
            | "refusal"
            | "model_context_window_exceeded",
        ) => Outcome::Complete,
        _ => Outcome::Partial,
    };
    observations.push(UsageObservation {
        identity,
        logical_alias,
        coverage,
        kind: EventKind::Request,
        outcome,
        record_end_offset: end,
        model: None,
        project: None,
        event_at_ms,
        observed_at_ms: request.received_at_ms,
        reported,
        semantics: UsageSemantics::ClaudeV1,
        durations: Default::default(),
    });
    Ok(Projection::Observed)
}

/// Import a bounded batch from an already-open, caller-selected source. Use
/// the same scoped stream, key and producer version on resume. The caller
/// owns file identity verification and explicitly signals rotation. A changed
/// file with the same size cannot be identified from its length alone.
pub fn import_history<R: Read + Seek>(
    store: &mut Store,
    input: &mut R,
    request: &HistoryImport<'_>,
) -> Result<HistoryReport, HistoryError> {
    let source = request.source;
    if source.provider != Provider::ClaudeCode
        || source.kind != SourceKind::Log
        || source.coverage != Coverage::RequestEvents
        || source.adapter_version != PARSER_VERSION
    {
        return Err(HistoryError::InvalidSource);
    }
    if !numeric_version(request.expected_version) {
        return Err(HistoryError::UnsupportedVersion);
    }
    store.require_source(source)?;
    let binding = scoped_identity(
        request.identity_key,
        source.id,
        &[
            b"claude-history-v1",
            &request.stream,
            request.expected_version.as_bytes(),
        ],
    );
    let old = store.cursor(source.id, &request.stream)?;
    let start = match old.as_ref().map(|c| c.checkpoint) {
        None if request.generation == 0 => 0,
        Some(c) if c.parser_version == PARSER_VERSION && c.boundary == Some(binding) => {
            if request.generation == c.generation {
                c.committed_offset
            } else if c.generation.checked_add(1) == Some(request.generation) {
                0
            } else {
                return Err(HistoryError::CheckpointMismatch);
            }
        }
        _ => return Err(HistoryError::CheckpointMismatch),
    };
    let size = input.seek(SeekFrom::End(0)).map_err(|_| HistoryError::Io)?;
    let start_unsigned = u64::try_from(start).map_err(|_| HistoryError::CheckpointMismatch)?;
    let available = size
        .checked_sub(start_unsigned)
        .ok_or(HistoryError::CheckpointMismatch)?;
    input
        .seek(SeekFrom::Start(start_unsigned))
        .map_err(|_| HistoryError::Io)?;
    let mut reader = BufReader::new(input.take(available));
    let mut offset = start;
    let mut line = Vec::new();
    let mut observations = Vec::new();
    let mut report = HistoryReport::default();
    while report.complete_lines < MAX_LINES && offset - start < MAX_BATCH_BYTES {
        line.clear();
        let bytes = reader
            .by_ref()
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)
            .map_err(|_| HistoryError::Io)?;
        if line.last() != Some(&b'\n') {
            if bytes > MAX_LINE_BYTES {
                return Err(HistoryError::OversizedRecord);
            }
            report.partial_line = bytes != 0;
            break;
        }
        offset = offset.checked_add(bytes as i64).ok_or(HistoryError::Io)?;
        report.complete_lines += 1;
        match project(&line, offset, request, &mut observations)? {
            Projection::Observed => (),
            Projection::Skip => report.skipped += 1,
            Projection::Reject => report.rejected += 1,
        }
    }
    report.observations = observations.len();
    report.more = !report.partial_line
        && (report.complete_lines == MAX_LINES || offset - start >= MAX_BATCH_BYTES)
        && (offset as u64) < size;
    if report.complete_lines != 0
        || old
            .as_ref()
            .is_some_and(|c| c.checkpoint.generation != request.generation)
    {
        store.ingest(&IngestBatch {
            source: source.id,
            stream: request.stream,
            expected_version: old.as_ref().map_or(0, |c| c.state_version),
            next: StreamCheckpoint {
                generation: request.generation,
                committed_offset: offset,
                parser_version: PARSER_VERSION,
                boundary: Some(binding),
                ..Default::default()
            },
            committed_at_ms: request.received_at_ms,
            observations,
        })?;
    }
    report.committed_offset = offset;
    Ok(report)
}
