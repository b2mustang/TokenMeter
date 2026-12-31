use crate::{
    history::{HistoryError, HistoryImport, import_history},
    mailbox::{CAPACITY, Mailbox, MailboxError},
    statusline::{
        AccountBinding, ClaudeVersion, StatusError, WindowKind, parse_statusline, quota_query,
        snapshots,
    },
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use tokenmeter_core::{
    quota::{Availability, QuotaView},
    storage::{Coverage, Provider, ScopeKind, SourceKind, SourceRegistration, Store, StoreError},
    usage_store::{ModelSelection, TimeSelection, UsageQuery},
};
use uuid::Uuid;

#[derive(Debug)]
pub enum Error {
    Arguments,
    Clock,
    File,
    Random,
    Output,
    Mailbox(MailboxError),
    Store(StoreError),
    Report(StatusError),
    History(HistoryError),
}
impl From<MailboxError> for Error {
    fn from(e: MailboxError) -> Self {
        Self::Mailbox(e)
    }
}
impl From<StoreError> for Error {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}
impl From<StatusError> for Error {
    fn from(e: StatusError) -> Self {
        Self::Report(e)
    }
}
impl From<HistoryError> for Error {
    fn from(e: HistoryError) -> Self {
        Self::History(e)
    }
}

fn now() -> Result<i64, Error> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Clock)?
        .as_millis()
        .try_into()
        .map_err(|_| Error::Clock)
}
fn profile_id(source: Uuid, purpose: &[u8]) -> Uuid {
    let mut h = Sha256::new();
    h.update(b"TokenMeter/ClaudeProfile/v1");
    h.update(source.as_bytes());
    h.update(purpose);
    let hash = h.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&hash[..16]);
    Uuid::from_bytes(bytes)
}
fn registration(id: Uuid, coverage: Coverage, consented_at_ms: i64) -> SourceRegistration {
    SourceRegistration {
        id,
        scope: profile_id(id, b"isolated-scope"),
        host: profile_id(id, b"profile-host"),
        scope_kind: ScopeKind::UnknownIsolated,
        provider: Provider::ClaudeCode,
        kind: if coverage == Coverage::Quota {
            SourceKind::Statusline
        } else {
            SourceKind::Log
        },
        coverage,
        consented_at_ms,
        adapter_version: 1,
    }
}

pub fn initialize(dir: &Path, id: Uuid) -> Result<(), Error> {
    let mailbox = Mailbox::initialize(dir, id)?;
    mailbox
        .open_store()?
        .register_source(&registration(id, Coverage::Quota, now()?))?;
    Ok(())
}
pub fn capture(dir: &Path, id: Uuid, input: impl Read) -> Result<(), Error> {
    let mut mailbox = Mailbox::open(dir, id)?;
    let report = parse_statusline(input)?;
    mailbox.publish(&report, now()?)?;
    Ok(())
}
pub fn revoke(dir: &Path, id: Uuid) -> Result<(), Error> {
    let mut mailbox = Mailbox::open(dir, id)?;
    let pause = mailbox
        .open_store()
        .map_err(Error::from)
        .and_then(|mut store| {
            store
                .set_source_consent(id, profile_id(id, b"isolated-scope"), None)
                .map_err(Error::from)
        });
    mailbox.revoke()?;
    pause
}
#[derive(Serialize)]
pub struct Window {
    availability: &'static str,
    pub used_scale4: Option<i64>,
    pub reset_at_ms: Option<i64>,
    received_at_ms: i64,
    last_distinct_at_ms: i64,
    provider_measured_at_ms: Option<i64>,
    pub stale: bool,
}
impl From<QuotaView> for Window {
    fn from(q: QuotaView) -> Self {
        Self {
            availability: match q.availability {
                Availability::Available => "available",
                Availability::Partial => "partial",
                Availability::Unavailable => "unavailable",
            },
            used_scale4: q.used,
            reset_at_ms: q.reset_at_ms,
            received_at_ms: q.received_at_ms,
            last_distinct_at_ms: q.last_distinct_at_ms,
            provider_measured_at_ms: q.provider_measured_at_ms,
            stale: q.stale,
        }
    }
}
#[derive(Serialize)]
pub struct Reading {
    source: &'static str,
    attribution: &'static str,
    /// The Claude Code version behind the last imported callback.
    producer_version: Option<ClaudeVersion>,
    /// False when that version is newer than the reviewed callback schema.
    producer_version_reviewed: Option<bool>,
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
}
pub fn read(dir: &Path, id: Uuid) -> Result<Reading, Error> {
    let mut mailbox = Mailbox::open(dir, id)?;
    let mut store = mailbox.open_store()?;
    let source = registration(id, Coverage::Quota, 0);
    store.require_source(&source)?;
    for entry in mailbox.peek(CAPACITY)? {
        let pair = snapshots(
            &entry.report,
            id,
            source.scope,
            entry.id,
            entry.received_ms,
            AccountBinding::Unknown,
        )?;
        store.store_quotas(&pair)?;
        mailbox.ack(entry.id)?;
    }
    let now = now()?;
    let latest = |kind| {
        store
            .latest_quota(&quota_query(id, source.scope, kind), now)
            .map(|s| s.map(Window::from))
    };
    let five_hour = latest(WindowKind::FiveHour)?;
    let seven_day = latest(WindowKind::SevenDay)?;
    let producer_version = mailbox.imported_version()?;
    Ok(Reading {
        source: "Claude Code statusLine",
        attribution: "unknown",
        producer_version,
        producer_version_reviewed: producer_version.map(ClaudeVersion::is_reviewed),
        five_hour,
        seven_day,
    })
}

#[derive(Serialize)]
pub struct Reconciliation {
    complete_lines: usize,
    observations: usize,
    skipped: usize,
    rejected: usize,
    oversized: usize,
    partial_line: bool,
    canonical_events: usize,
    included_events: usize,
    conflicted_events: usize,
    unresolved_overlap: usize,
    known_input: Option<i128>,
    unknown_input_events: usize,
    known_output: Option<i128>,
    unknown_output_events: usize,
    known_total: Option<i128>,
    unknown_total_events: usize,
}
pub fn reconcile(version: &str, path: &Path) -> Result<Reconciliation, Error> {
    if !path.is_absolute() || path.extension().and_then(|s| s.to_str()) != Some("jsonl") {
        return Err(Error::Arguments);
    }
    let mut store = Store::in_memory()?;
    let source = registration(Uuid::new_v4(), Coverage::RequestEvents, now()?);
    store.register_source(&source)?;
    let meta = std::fs::symlink_metadata(path).map_err(|_| Error::File)?;
    if !meta.is_file() {
        return Err(Error::File);
    }
    let mut file = File::open(path).map_err(|_| Error::File)?;
    let mut key = [0; 32];
    getrandom::fill(&mut key).map_err(|_| Error::Random)?;
    let request = HistoryImport {
        source: &source,
        stream: [0; 32],
        generation: 0,
        identity_key: &key,
        expected_version: Some(version),
        received_at_ms: now()?,
    };
    let (mut lines, mut obs, mut skipped, mut rejected, mut oversized) = (0, 0, 0, 0, 0);
    let partial_line = loop {
        let batch = import_history(&mut store, &mut file, &request)?;
        lines += batch.complete_lines;
        obs += batch.observations;
        skipped += batch.skipped;
        rejected += batch.rejected;
        oversized += batch.oversized;
        if !batch.more {
            break batch.partial_line;
        }
    };
    let summary = store.usage_summary(UsageQuery {
        scope: source.scope,
        host: source.host,
        model: ModelSelection::Any,
        time: TimeSelection::All,
    })?;
    Ok(Reconciliation {
        complete_lines: lines,
        observations: obs,
        skipped,
        rejected,
        oversized,
        partial_line,
        canonical_events: summary.canonical_events,
        included_events: summary.included_events,
        conflicted_events: summary.conflicted_events,
        unresolved_overlap: summary.unresolved_overlap,
        known_input: summary.input.known_sum,
        unknown_input_events: summary.input.unknown_events,
        known_output: summary.output.known_sum,
        unknown_output_events: summary.output.unknown_events,
        known_total: summary.total.known_sum,
        unknown_total_events: summary.total.unknown_events,
    })
}

fn emit(value: &impl Serialize) -> Result<(), Error> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, value).map_err(|_| Error::Output)?;
    writeln!(out).map_err(|_| Error::Output)
}

pub fn run(args: &[std::ffi::OsString]) -> Result<(), Error> {
    let Some((action, args)) = args.split_first() else {
        return Err(Error::Arguments);
    };
    match (action.to_str(), args) {
        (Some("init"), [dir]) => {
            let id = Uuid::new_v4();
            initialize(Path::new(dir), id)?;
            writeln!(io::stdout().lock(), "{id}").map_err(|_| Error::Output)
        }
        (Some("reconcile"), [version, path]) => emit(&reconcile(
            version.to_str().ok_or(Error::Arguments)?,
            Path::new(path),
        )?),
        (Some(action @ ("capture" | "read" | "watch" | "revoke")), [dir, source]) => {
            let id = Uuid::parse_str(source.to_str().ok_or(Error::Arguments)?)
                .map_err(|_| Error::Arguments)?;
            let path = Path::new(dir);
            match action {
                "capture" => {
                    capture(path, id, io::stdin().lock())?;
                    writeln!(io::stdout().lock(), "TokenMeter").map_err(|_| Error::Output)
                }
                "read" => emit(&read(path, id)?),
                "revoke" => revoke(path, id),
                _ => {
                    let mut delay = 2;
                    loop {
                        match read(path, id) {
                            Ok(view) => {
                                emit(&view)?;
                                delay = 2;
                            }
                            Err(
                                Error::Mailbox(MailboxError::Busy) | Error::Store(StoreError::Busy),
                            ) => {
                                delay = (delay * 2).min(30);
                            }
                            Err(e) => return Err(e),
                        }
                        std::thread::sleep(std::time::Duration::from_secs(delay));
                    }
                }
            }
        }
        _ => Err(Error::Arguments),
    }
}
