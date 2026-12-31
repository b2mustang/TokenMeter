//! Codex session JSONL mapping for a user-selected file. Two record types report
//! the exact usage of one completed response under the provider's response ID:
//! `token_usage_record`, and the `raw_response_completed` event that a parent
//! session keeps for its reviewer threads. The same response can appear as both,
//! in different files, so the response ID is the event identity.
//!
//! `token_count` events are running session totals that can be estimated or
//! replayed. They are counted for coverage and never imported as usage.
use std::io::{Read, Seek};

use serde::Deserialize;
use serde_json::value::RawValue;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokenmeter_core::log_import::{ImportError, ImportReport, LogImport, Projection, import_log};
use tokenmeter_core::storage::{Provider, SourceRegistration, Store, scoped_identity};
use tokenmeter_core::usage::{RegistryLabel, ReportedUsage, UsageSemantics, normalize};
use tokenmeter_core::usage_store::{EventKind, Outcome, Overlap, SourceIdentity, UsageObservation};

const PARSER_VERSION: u32 = 1;

pub struct HistoryImport<'a> {
    pub source: &'a SourceRegistration,
    pub stream: [u8; 32],
    /// Zero for a new stream. Increment explicitly on confirmed replacement.
    pub generation: i64,
    pub identity_key: &'a [u8; 32],
    pub received_at_ms: i64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HistoryReport {
    pub import: ImportReport,
    /// Running session totals seen in this batch. A file with totals but no
    /// observations holds usage that this importer cannot attribute.
    pub session_totals: usize,
}

#[derive(Deserialize)]
struct Header<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    timestamp: Option<&'a str>,
    #[serde(borrow)]
    payload: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Event<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
}

#[derive(Deserialize)]
struct UsageRecord<'a> {
    response_id: Option<&'a str>,
    model: Option<&'a str>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct RawResponse<'a> {
    response_id: Option<&'a str>,
    token_usage: Option<Usage>,
    #[serde(borrow)]
    guardian: Option<Reviewer<'a>>,
}

#[derive(Deserialize)]
struct Reviewer<'a> {
    model: Option<&'a str>,
    #[serde(default)]
    incomplete_error: bool,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: Option<i64>,
    cached_input_tokens: Option<i64>,
    cache_write_input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    reasoning_output_tokens: Option<i64>,
    total_tokens: Option<i64>,
}

struct Response<'a> {
    id: Option<&'a str>,
    model: Option<&'a str>,
    outcome: Outcome,
    usage: Usage,
}

fn response_id(id: &str) -> bool {
    id.strip_prefix("resp_").is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix.len() <= 120
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    })
}

/// Read the response from a record that reports one. `Ok(None)` is any other record.
fn response<'a>(
    kind: &str,
    payload: &'a RawValue,
    session_totals: &mut usize,
) -> Result<Option<Response<'a>>, serde_json::Error> {
    match kind {
        "token_usage_record" => {
            let record: UsageRecord<'_> = serde_json::from_str(payload.get())?;
            Ok(record.usage.map(|usage| Response {
                id: record.response_id,
                model: record.model,
                outcome: Outcome::Complete,
                usage,
            }))
        }
        "event_msg" => match serde_json::from_str::<Event<'_>>(payload.get())?.kind {
            "raw_response_completed" => {
                let record: RawResponse<'_> = serde_json::from_str(payload.get())?;
                let reviewer = record.guardian;
                Ok(record.token_usage.map(|usage| Response {
                    id: record.response_id,
                    model: reviewer.as_ref().and_then(|r| r.model),
                    outcome: if reviewer.is_some_and(|r| r.incomplete_error) {
                        Outcome::Partial
                    } else {
                        Outcome::Complete
                    },
                    usage,
                }))
            }
            "token_count" => {
                *session_totals += 1;
                Ok(None)
            }
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}

fn project(
    line: &[u8],
    end: i64,
    request: &HistoryImport<'_>,
    session_totals: &mut usize,
) -> Projection {
    let Ok(header) = serde_json::from_slice::<Header<'_>>(line) else {
        return Projection::Reject;
    };
    let Some(payload) = header.payload else {
        return Projection::Skip;
    };
    let response = match response(header.kind, payload, session_totals) {
        Ok(Some(response)) => response,
        Ok(None) => return Projection::Skip,
        Err(_) => return Projection::Reject,
    };
    let usage = response.usage;
    let reported = ReportedUsage {
        input: usage.input_tokens,
        output: usage.output_tokens,
        cache_read: usage.cached_input_tokens,
        cache_write: usage.cache_write_input_tokens,
        reasoning: usage.reasoning_output_tokens,
        total: usage.total_tokens,
        ..Default::default()
    };
    if normalize(UsageSemantics::CodexV1, reported).is_err() {
        return Projection::Reject;
    }
    let event_at_ms = match header.timestamp {
        None => None,
        Some(s) => match OffsetDateTime::parse(s, &Rfc3339) {
            Ok(t) => i64::try_from(t.unix_timestamp_nanos().div_euclid(1_000_000)).ok(),
            Err(_) => return Projection::Reject,
        },
    };
    let (identity, logical_alias, coverage) = match response.id {
        Some(id) if response_id(id) => {
            let fields: &[&[u8]] = &[b"codex-response-v1", id.as_bytes()];
            let digest = |namespace| scoped_identity(request.identity_key, namespace, fields);
            (
                SourceIdentity::Native(digest(request.source.id)),
                Some(digest(request.source.scope)),
                Overlap::Authoritative,
            )
        }
        // Without a trusted response ID, a copy cannot be told from new usage.
        _ => (
            SourceIdentity::Record { ordinal: 0 },
            None,
            Overlap::PossiblyDuplicated,
        ),
    };
    Projection::Observed {
        observation: Box::new(UsageObservation {
            identity,
            logical_alias,
            coverage,
            kind: EventKind::Request,
            outcome: response.outcome,
            record_end_offset: end,
            model: None,
            project: None,
            event_at_ms,
            observed_at_ms: request.received_at_ms,
            reported,
            semantics: UsageSemantics::CodexV1,
            durations: Default::default(),
        }),
        model: response.model.and_then(|m| RegistryLabel::new(m).ok()),
    }
}

/// Import a bounded batch from an already-open, caller-selected source. Use the
/// same stream and key on resume, and one source for every file of a profile so
/// that copies of a response reconcile across files.
pub fn import_history<R: Read + Seek>(
    store: &mut Store,
    input: &mut R,
    request: &HistoryImport<'_>,
) -> Result<HistoryReport, ImportError> {
    let mut session_totals = 0;
    let import = import_log(
        store,
        input,
        &LogImport {
            source: request.source,
            provider: Provider::Codex,
            parser_version: PARSER_VERSION,
            stream: request.stream,
            generation: request.generation,
            identity_key: request.identity_key,
            binding: &[b"codex-history-v1"],
            received_at_ms: request.received_at_ms,
        },
        |line, end| Ok(project(line, end, request, &mut session_totals)),
    )?;
    Ok(HistoryReport {
        import,
        session_totals,
    })
}
