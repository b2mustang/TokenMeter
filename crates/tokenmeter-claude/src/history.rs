//! Candidate Claude Code JSONL mapping for a user-selected file. This importer
//! has no path discovery or quota interface.
use std::io::{BufReader, Read, Seek};

use serde::Deserialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokenmeter_core::log_import::{LogImport, Projection, import_log};
use tokenmeter_core::storage::{Provider, SourceRegistration, Store, scoped_identity};
use tokenmeter_core::usage::{RegistryLabel, ReportedUsage, UsageSemantics, normalize};
use tokenmeter_core::usage_store::{EventKind, Outcome, Overlap, SourceIdentity, UsageObservation};

pub use tokenmeter_core::log_import::{ImportError as HistoryError, ImportReport as HistoryReport};

const PARSER_VERSION: u32 = 1;

pub struct HistoryImport<'a> {
    pub source: &'a SourceRegistration,
    pub stream: [u8; 32],
    /// Zero for a new stream. Increment explicitly on confirmed replacement.
    pub generation: i64,
    pub identity_key: &'a [u8; 32],
    /// Require one exact producer version. Without it, each assistant record must
    /// name a numeric version, because an update can land within one session file.
    pub expected_version: Option<&'a str>,
    pub received_at_ms: i64,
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
    model: Option<&'a str>,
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

fn project(line: &[u8], end: i64, request: &HistoryImport<'_>) -> Result<Projection, HistoryError> {
    // Inspect the header first: non-assistant messages can contain arbitrary
    // structures where an assistant message normally has numeric fields.
    let Ok(header) = serde_json::from_slice::<Header<'_>>(line) else {
        return Ok(Projection::Reject);
    };
    if header.kind != "assistant" {
        return Ok(Projection::Skip);
    }
    match request.expected_version {
        Some(expected) if header.version != Some(expected) => {
            return Err(HistoryError::UnsupportedVersion);
        }
        None if !header.version.is_some_and(numeric_version) => return Ok(Projection::Reject),
        _ => (),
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
    let observation = Box::new(UsageObservation {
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
    // Synthetic local messages carry a bracketed placeholder instead of a model.
    let model = record
        .message
        .model
        .and_then(|name| RegistryLabel::new(name).ok());
    Ok(Projection::Observed { observation, model })
}

/// Import a bounded batch from an already-open, caller-selected source. Use
/// the same scoped stream, key and producer version on resume.
pub fn import_history<R: Read + Seek>(
    store: &mut Store,
    input: &mut R,
    request: &HistoryImport<'_>,
) -> Result<HistoryReport, HistoryError> {
    if request
        .expected_version
        .is_some_and(|v| !numeric_version(v))
    {
        return Err(HistoryError::UnsupportedVersion);
    }
    let binding: &[&[u8]] = &[
        b"claude-history-v1",
        request.expected_version.unwrap_or_default().as_bytes(),
    ];
    import_log(
        store,
        &mut BufReader::new(input),
        &LogImport {
            source: request.source,
            provider: Provider::ClaudeCode,
            parser_version: PARSER_VERSION,
            stream: request.stream,
            generation: request.generation,
            identity_key: request.identity_key,
            binding,
            received_at_ms: request.received_at_ms,
        },
        |line, end| project(line, end, request),
    )
}
