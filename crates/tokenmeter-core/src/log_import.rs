//! Resumable imports of append-only JSON Lines files. A provider adapter supplies
//! only the projection from one complete line to allowlisted numeric metadata.
use std::io::{BufRead, Read, Seek, SeekFrom};

use uuid::Uuid;

use crate::storage::{
    Coverage, Provider, SourceKind, SourceRegistration, Store, StoreError, scoped_identity,
};
use crate::usage::RegistryLabel;
use crate::usage_store::{IngestBatch, StreamCheckpoint, UsageObservation};

pub const MAX_LINES: usize = 1024;
/// Usage records are small. Longer lines carry conversation or tool content.
pub const MAX_LINE_BYTES: usize = 1 << 20;
const MAX_BATCH_BYTES: i64 = 4 << 20;

/// Text that can be read from a given position.
pub trait LogInput: BufRead {
    /// Continue at `offset`. Returns the number of bytes that may be read from
    /// there, or `None` if this text cannot be read from that position.
    fn resume(&mut self, offset: u64) -> std::io::Result<Option<u64>>;
}

/// A file can grow during the import. What is added waits for the next batch.
impl<R: BufRead + Seek> LogInput for R {
    fn resume(&mut self, offset: u64) -> std::io::Result<Option<u64>> {
        let Some(available) = self.seek(SeekFrom::End(0))?.checked_sub(offset) else {
            return Ok(None);
        };
        self.seek(SeekFrom::Start(offset))?;
        Ok(Some(available))
    }
}

pub struct LogImport<'a> {
    pub source: &'a SourceRegistration,
    pub provider: Provider,
    pub parser_version: u32,
    pub stream: [u8; 32],
    /// Zero for a new stream. Increment explicitly on confirmed replacement.
    pub generation: i64,
    pub identity_key: &'a [u8; 32],
    /// Adapter fields that must stay the same when a stream resumes.
    pub binding: &'a [&'a [u8]],
    pub received_at_ms: i64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ImportReport {
    pub complete_lines: usize,
    /// Observations offered for reconciliation, including updates and replays.
    pub observations: usize,
    /// Recognized records that carry no usage for this adapter.
    pub skipped: usize,
    /// Malformed lines and invalid numeric data omitted from this import.
    pub rejected: usize,
    /// Complete lines over the size limit, passed over without being parsed.
    pub oversized: usize,
    pub committed_offset: i64,
    pub partial_line: bool,
    pub more: bool,
}

/// Safe, payload-free errors. Each leaves the entire current batch uncommitted.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ImportError {
    InvalidSource,
    UnsupportedVersion,
    CheckpointMismatch,
    Io,
    Storage(StoreError),
}

impl From<StoreError> for ImportError {
    fn from(value: StoreError) -> Self {
        Self::Storage(value)
    }
}

pub enum Projection {
    Observed {
        observation: Box<UsageObservation>,
        /// Registered for the source's provider before the batch is committed.
        model: Option<RegistryLabel>,
    },
    Skip,
    Reject,
}

enum Line {
    Complete(usize),
    Oversized(usize),
    Partial,
    End,
}

/// Read one line without retaining more than the limit. The remainder of a
/// longer line is discarded in place, and only counts once its newline exists.
fn next_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> std::io::Result<Line> {
    line.clear();
    let mut bytes = reader
        .by_ref()
        .take(MAX_LINE_BYTES as u64 + 1)
        .read_until(b'\n', line)?;
    if line.last() == Some(&b'\n') {
        return Ok(Line::Complete(bytes));
    }
    if bytes <= MAX_LINE_BYTES {
        return Ok(if bytes == 0 { Line::End } else { Line::Partial });
    }
    line.clear();
    loop {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Ok(Line::Partial);
        }
        let newline = buffer.iter().position(|&b| b == b'\n');
        let used = newline.map_or(buffer.len(), |at| at + 1);
        reader.consume(used);
        bytes += used;
        if newline.is_some() {
            return Ok(Line::Oversized(bytes));
        }
    }
}

/// Import a bounded batch from an already-open, caller-selected source. Use the
/// same stream, key and binding on resume. The caller owns file identity checks
/// and explicitly signals rotation. A changed file with the same size cannot be
/// identified from its length alone.
pub fn import_log<R: LogInput>(
    store: &mut Store,
    input: &mut R,
    request: &LogImport<'_>,
    mut project: impl FnMut(&[u8], i64) -> Result<Projection, ImportError>,
) -> Result<ImportReport, ImportError> {
    let source = request.source;
    if source.provider != request.provider
        || source.kind != SourceKind::Log
        || source.coverage != Coverage::RequestEvents
        || source.adapter_version != request.parser_version
    {
        return Err(ImportError::InvalidSource);
    }
    // Consent precedes any inspection of the input.
    store.require_source(source)?;
    let fields = [&[request.stream.as_slice()], request.binding].concat();
    let binding = scoped_identity(request.identity_key, source.id, &fields);
    let old = store.cursor(source.id, &request.stream)?;
    let start = match old.as_ref().map(|c| c.checkpoint) {
        None if request.generation == 0 => 0,
        Some(c) if c.parser_version == request.parser_version && c.boundary == Some(binding) => {
            if request.generation == c.generation {
                c.committed_offset
            } else if c.generation.checked_add(1) == Some(request.generation) {
                0
            } else {
                return Err(ImportError::CheckpointMismatch);
            }
        }
        _ => return Err(ImportError::CheckpointMismatch),
    };
    let available = u64::try_from(start)
        .map(|start| input.resume(start).map_err(|_| ImportError::Io))
        .map_err(|_| ImportError::CheckpointMismatch)??
        .ok_or(ImportError::CheckpointMismatch)?;
    let mut reader = input.take(available);
    let mut offset = start;
    let mut line = Vec::new();
    let mut observed = Vec::new();
    let mut report = ImportReport::default();
    while report.complete_lines < MAX_LINES && offset - start < MAX_BATCH_BYTES {
        let (bytes, complete) = match next_line(&mut reader, &mut line) {
            Ok(Line::Complete(bytes)) => (bytes, true),
            Ok(Line::Oversized(bytes)) => (bytes, false),
            Ok(Line::Partial) => {
                report.partial_line = true;
                break;
            }
            Ok(Line::End) => break,
            Err(_) => return Err(ImportError::Io),
        };
        offset = i64::try_from(bytes)
            .ok()
            .and_then(|bytes| offset.checked_add(bytes))
            .ok_or(ImportError::Io)?;
        report.complete_lines += 1;
        if !complete {
            report.oversized += 1;
            continue;
        }
        match project(&line, offset)? {
            Projection::Observed { observation, model } => observed.push((observation, model)),
            Projection::Skip => report.skipped += 1,
            Projection::Reject => report.rejected += 1,
        }
    }
    report.observations = observed.len();
    report.more =
        !report.partial_line && !reader.fill_buf().map_err(|_| ImportError::Io)?.is_empty();
    report.committed_offset = offset;
    if report.complete_lines != 0
        || old
            .as_ref()
            .is_some_and(|c| c.checkpoint.generation != request.generation)
    {
        let mut observations = Vec::with_capacity(observed.len());
        // A log names the same few models over and over.
        let mut models = Vec::<(RegistryLabel, Uuid)>::new();
        for (mut observation, model) in observed {
            if let Some(label) = model {
                let known = models.iter().find(|(name, _)| *name == label);
                observation.model = Some(match known {
                    Some((_, id)) => *id,
                    None => {
                        let id = store.register_model(request.provider, &label, None, None)?;
                        models.push((label, id));
                        id
                    }
                });
            }
            observations.push(*observation);
        }
        store.ingest(&IngestBatch {
            source: source.id,
            stream: request.stream,
            expected_version: old.as_ref().map_or(0, |c| c.state_version),
            next: StreamCheckpoint {
                generation: request.generation,
                committed_offset: offset,
                parser_version: request.parser_version,
                boundary: Some(binding),
                ..Default::default()
            },
            committed_at_ms: request.received_at_ms,
            observations,
        })?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use std::io::BufReader;

    use super::*;

    #[test]
    fn long_lines_are_discarded_only_once_complete_and_never_retained() {
        let mut data = vec![b'x'; MAX_LINE_BYTES + 10];
        let mut line = Vec::new();
        assert!(matches!(
            next_line(&mut data.as_slice(), &mut line).unwrap(),
            Line::Partial
        ));
        data.extend_from_slice(b"\nnext\ntail");
        let mut reader = BufReader::with_capacity(7, data.as_slice());
        assert!(matches!(
            next_line(&mut reader, &mut line).unwrap(),
            Line::Oversized(bytes) if bytes == MAX_LINE_BYTES + 11
        ));
        assert!(line.is_empty());
        assert!(matches!(
            next_line(&mut reader, &mut line).unwrap(),
            Line::Complete(5)
        ));
        assert_eq!(line, b"next\n");
        assert!(matches!(
            next_line(&mut reader, &mut line).unwrap(),
            Line::Partial
        ));
        assert!(matches!(
            next_line(&mut reader, &mut line).unwrap(),
            Line::End
        ));
        // The limit applies to content, so a line of exactly that size is kept.
        let mut exact = vec![b'y'; MAX_LINE_BYTES];
        exact.push(b'\n');
        assert!(matches!(
            next_line(&mut exact.as_slice(), &mut line).unwrap(),
            Line::Complete(_)
        ));
    }
}
