//! Reports for a company's closed network, through a folder that everyone there
//! can reach or a server that knows each person by a key. Reporting is off until
//! the user turns it on.
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use tokenmeter_core::storage::StoreError;
use tokenmeter_core::tasks;
use tokenmeter_core::usage_store::{MetricTotal, UsageGroup};
use tokenmeter_remote::{Address, Client, Connection, Fingerprint, Key, RemoteError};
use tokenmeter_report::{
    Cost, Count, Counts, Day, Folder, LONGEST_NAME, MAX_DAYS, Report, Row, Source, is_label, merge,
    read_folder,
};
use uuid::Uuid;

use super::{Service, ServiceError, State, Worker, is_due, lock, now_ms};
use crate::export::{self, ExportFormat};
use crate::profile::{ReportServer, ReportTarget, Reporting, SourceName};
use crate::secrets::SecretStore;
use crate::view::{CompanyRow, CompanyView, PersonView, ReportServerView, ReportingView, UsageRow};

/// Provisional, like the other cadences.
const REPORT_EVERY: Duration = Duration::from_secs(15 * 60);
const DAY_MS: i64 = 86_400_000;
/// Far more than one person needs.
const MAX_PERIODS: usize = 1_000;

/// What became of the last report. Kept in memory only.
#[derive(Default)]
pub(super) struct Progress {
    /// None asks for a new report now.
    started_ms: Option<i64>,
    written_ms: Option<i64>,
    problem: Option<ServiceError>,
}

/// A report on its way. A folder in the network can take long to answer, so this
/// has its own thread, and there is never more than one.
pub(super) type Writing = JoinHandle<(Uuid, Result<(), ServiceError>)>;

impl From<RemoteError> for ServiceError {
    fn from(error: RemoteError) -> Self {
        match error {
            RemoteError::Unreachable => Self::ReportServer,
            RemoteError::Certificate => Self::ReportCertificate,
            RemoteError::Refused => Self::ReportKey,
            RemoteError::Answer => Self::ReportAnswer,
        }
    }
}

/// Everything needed to reach the folder or the server, without holding up
/// anything else in the meantime.
struct Route {
    target: ReportTarget,
    key_name: String,
}

impl Route {
    fn of(reporting: &Reporting) -> Self {
        Self {
            target: reporting.target.clone(),
            key_name: reporting.key_name(),
        }
    }

    fn client(
        &self,
        server: &ReportServer,
        secrets: &dyn SecretStore,
    ) -> Result<Client, ServiceError> {
        let key = secrets.read(&self.key_name)?;
        let address = Address::parse(&server.address);
        let certificate = Fingerprint::parse(&server.certificate);
        Ok(Client::new(Connection {
            address: address.ok_or(ServiceError::Profile)?,
            certificate: certificate.ok_or(ServiceError::Profile)?,
            key: key
                .as_deref()
                .and_then(Key::parse)
                .ok_or(ServiceError::SecretStore)?,
        }))
    }

    fn write(&self, report: &Report, secrets: &dyn SecretStore) -> Result<(), ServiceError> {
        match &self.target {
            ReportTarget::Folder(folder) => {
                let written = report.write(Path::new(folder));
                written.map_err(|_| ServiceError::ReportFolder)
            }
            ReportTarget::Server(server) => Ok(self.client(server, secrets)?.send(report)?),
        }
    }

    fn read(&self, first: Day, secrets: &dyn SecretStore) -> Result<Folder, ServiceError> {
        match &self.target {
            ReportTarget::Folder(folder) => {
                read_folder(Path::new(folder), first).map_err(|_| ServiceError::ReportFolder)
            }
            ReportTarget::Server(server) => Ok(self.client(server, secrets)?.read(first)?),
        }
    }
}

fn report_source(name: SourceName) -> Option<Source> {
    match name {
        SourceName::ClaudeHistory => Some(Source::ClaudeHistory),
        SourceName::CodexHistory => Some(Source::CodexHistory),
        SourceName::Ollama => Some(Source::Ollama),
        SourceName::LmStudio => Some(Source::LmStudio),
        SourceName::ClaudeQuota | SourceName::CodexQuota | SourceName::Telemetry => None,
    }
}

fn source_name(source: Source) -> SourceName {
    match source {
        Source::ClaudeHistory => SourceName::ClaudeHistory,
        Source::CodexHistory => SourceName::CodexHistory,
        Source::Ollama => SourceName::Ollama,
        Source::LmStudio => SourceName::LmStudio,
    }
}

fn counts(group: &UsageGroup) -> Counts {
    let summary = &group.summary;
    let count = |total: &MetricTotal| Count {
        known: total.known_sum.and_then(|n| u64::try_from(n).ok()),
        unknown_requests: total.unknown_events as u64,
    };
    Counts {
        requests: summary.included_events as u64,
        incomplete: summary.incomplete_events as u64,
        excluded: (summary.canonical_events - summary.included_events) as u64,
        input: count(&summary.input),
        output: count(&summary.output),
        cache_read: count(&summary.cache_read),
        cache_write: count(&summary.cache_write),
        reasoning: count(&summary.reasoning),
        total: count(&summary.total),
        list_cost: group.list_cost.as_ref().map(|cost| Cost {
            nano_usd: (cost.priced > 0)
                .then(|| u64::try_from(cost.nano_usd).ok())
                .flatten(),
            priced: cost.priced as u64,
            at_least: cost.at_least as u64,
            unpriced: cost.unpriced as u64,
        }),
    }
}

/// A part of the reported time, and the index of its label.
type Piece = ((i64, i64), usize);
/// The day since 1970 and the task.
type Label = (i64, Option<String>);

/// Cut the reported time wherever the day or the task changes. A piece belongs
/// to one day and at most one task, so nothing in it counts twice.
fn pieces(reported: &[(i64, i64)], tasks: &[(i64, i64, &str)]) -> (Vec<Piece>, Vec<Label>) {
    let mut pieces = Vec::<Piece>::new();
    let mut labels = Vec::<Label>::new();
    for (start, end) in reported {
        let days = start.div_euclid(DAY_MS) + 1..=(end - 1).div_euclid(DAY_MS);
        let mut edges: Vec<_> = days.map(|day| day * DAY_MS).collect();
        let changes = tasks.iter().flat_map(|(from, to, _)| [*from, *to]);
        edges.extend(changes.filter(|at| start < at && at < end));
        edges.extend([*start, *end]);
        edges.sort_unstable();
        edges.dedup();
        for edge in edges.windows(2) {
            let (from, to) = (edge[0], edge[1]);
            // Two tasks overlap only if the clock was set back. The later one counts.
            let task = tasks.iter().rfind(|t| t.0 <= from && from < t.1);
            let label = (from.div_euclid(DAY_MS), task.map(|t| t.2.to_owned()));
            if labels.last() != Some(&label) {
                labels.push(label);
            }
            pieces.push(((from, to), labels.len() - 1));
        }
    }
    (pieces, labels)
}

impl State {
    /// Write the next report as soon as new data has been read.
    pub(super) fn report_soon(&mut self) {
        self.report.started_ms = None;
    }

    /// Everything that was recorded while reporting was on.
    fn report_rows(&self, now: i64) -> Result<Vec<Row>, StoreError> {
        let (Some(profile), Some(store)) = (&self.profile, &self.store) else {
            return Ok(Vec::new());
        };
        let Some(reporting) = &profile.reporting else {
            return Ok(Vec::new());
        };
        let first = (now.div_euclid(DAY_MS) - MAX_DAYS + 1) * DAY_MS;
        let mut periods = reporting.periods.clone();
        periods.sort_unstable();
        let reported: Vec<_> = tasks::spans(&periods, now)
            .into_iter()
            .map(|(start, end)| (start.max(first), end))
            .filter(|(start, end)| start < end)
            .collect();
        let tasks = match reporting.include_tasks {
            true => store.tasks()?,
            false => Vec::new(),
        };
        let mut spans: Vec<_> = tasks
            .iter()
            .flat_map(|task| {
                let spans = task.spans(now).into_iter();
                spans.map(|(start, end)| (start, end, task.name.as_str()))
            })
            .collect();
        spans.sort_unstable();
        let (pieces, labels) = pieces(&reported, &spans);
        let mut rows = Vec::new();
        for name in SourceName::USAGE {
            let (Some(settings), Some(source)) = (profile.sources.get(&name), report_source(name))
            else {
                continue;
            };
            for group in store.usage_in_ranges(settings.scope, profile.host, &pieces, &[])? {
                let Some((day, task)) = group.bucket.map(|bucket| &labels[bucket]) else {
                    continue;
                };
                rows.extend(Day::of(day * DAY_MS).map(|day| Row {
                    day,
                    source,
                    model: group.model.clone(),
                    task: task.clone(),
                    counts: counts(&group),
                }));
            }
        }
        // A task can stop and go on within a day.
        Ok(merge(rows, |row| {
            (row.day, row.source, row.model.clone(), row.task.clone())
        }))
    }

    /// The next report and the way it goes, if one is due.
    fn next_report(&mut self, now: i64) -> Option<(Route, Report)> {
        let reporting = self.profile.as_ref()?.reporting.as_ref()?;
        if !(reporting.is_on() || reporting.unsent)
            || !is_due(self.report.started_ms, REPORT_EVERY, now)
        {
            return None;
        }
        self.report.started_ms = Some(now);
        let name = reporting.name.clone();
        let (id, route) = (reporting.id, Route::of(reporting));
        let report = (self.report_rows(now).ok())
            .and_then(|rows| Report::new(id, name, now.max(0), rows))
            .map(|report| (route, report));
        if report.is_none() {
            self.report.problem = Some(ServiceError::Storage);
        }
        report
    }

    fn reported(&mut self, id: Uuid, result: Result<(), ServiceError>) {
        let reporting = self.profile.as_mut().and_then(|p| p.reporting.as_mut());
        // The user may have chosen another target in the meantime.
        let Some(reporting) = reporting.filter(|r| r.id == id) else {
            return;
        };
        self.report.problem = result.err();
        if result.is_ok() {
            self.report.written_ms = Some(now_ms());
            // Not if reporting was turned off meanwhile. That asks for a last one.
            if reporting.unsent && self.report.started_ms.is_some() {
                reporting.unsent = false;
                self.unsaved_changes = true;
            }
        }
    }
}

impl Worker {
    /// Note a finished report, and start the next one when it is due.
    pub(super) fn write_report(&mut self) {
        if let Some(done) = self.report.take_if(|thread| thread.is_finished())
            && let Ok((id, result)) = done.join()
        {
            lock(&self.state).reported(id, result);
        }
        if self.report.is_some() {
            return;
        }
        let Some((route, report)) = lock(&self.state).next_report(now_ms()) else {
            return;
        };
        let secrets: Arc<dyn SecretStore> = self.secrets.clone();
        self.report = std::thread::Builder::new()
            .name("tokenmeter-report".into())
            .spawn(move || (report.id, route.write(&report, secrets.as_ref())))
            .ok();
    }
}

/// The first of the days up to today, in UTC.
fn first_day(days: i64) -> Result<Day, ServiceError> {
    if !(1..=MAX_DAYS).contains(&days) {
        return Err(ServiceError::InvalidInput);
    }
    Day::of((now_ms().div_euclid(DAY_MS) - days + 1) * DAY_MS).ok_or(ServiceError::InvalidInput)
}

impl Service {
    pub fn reporting(&self) -> ReportingView {
        let state = lock(&self.state);
        let reporting = state.profile.as_ref().and_then(|p| p.reporting.as_ref());
        let (folder, server) = match reporting.map(|r| &r.target) {
            Some(ReportTarget::Folder(folder)) => (Some(folder.clone()), None),
            Some(ReportTarget::Server(server)) => {
                let view = ReportServerView {
                    address: server.address.clone(),
                    reader: server.reader,
                };
                (None, Some(view))
            }
            None => (None, None),
        };
        ReportingView {
            folder,
            server,
            name: reporting.map(|r| r.name.clone()).unwrap_or_default(),
            enabled: reporting.is_some_and(Reporting::is_on),
            include_tasks: reporting.is_some_and(|r| r.include_tasks),
            written_ms: state.report.written_ms,
            problem: state.report.problem,
        }
    }

    /// Use this shared folder. The caller lets the user choose it in a dialog of
    /// the system.
    pub fn set_report_folder(&self, folder: &Path) -> Result<(), ServiceError> {
        // Before the state is locked, because a network can take long to answer.
        if !(folder.is_absolute() && folder.is_dir()) {
            return Err(ServiceError::ReportFolder);
        }
        let folder = folder.to_str().ok_or(ServiceError::ReportFolder)?;
        self.set_report_target(ReportTarget::Folder(folder.to_owned()), String::new(), None)
    }

    /// Connect to a report server with the code that its administrator gave to
    /// the user. This asks the server whose code it is, which also proves that it
    /// works. Returns that name.
    pub fn set_report_server(&self, code: &str) -> Result<String, ServiceError> {
        let connection = Connection::parse(code).ok_or(ServiceError::ReportCode)?;
        let identity = Client::new(connection.clone()).identity()?;
        let server = ReportServer {
            address: connection.address.to_string(),
            certificate: connection.certificate.to_string(),
            reader: identity.reader,
        };
        let (target, name) = (ReportTarget::Server(server), identity.name);
        self.set_report_target(target, name.clone(), Some(&connection.key))?;
        Ok(name)
    }

    fn set_report_target(
        &self,
        target: ReportTarget,
        name: String,
        key: Option<&Key>,
    ) -> Result<(), ServiceError> {
        let mut state = lock(&self.state);
        if state.profile.is_none() {
            state.prepare(&self.config.data_dir, self.secrets.as_ref())?;
        }
        let problem = state.problem.unwrap_or(ServiceError::Storage);
        let profile = state.profile.as_mut().ok_or(problem)?;
        let old = profile.reporting.clone();
        let is_same = |old: &Reporting| match (&old.target, &target) {
            (ReportTarget::Folder(old), ReportTarget::Folder(new)) => old == new,
            // A new code for the same person. The report has to stay the same one,
            // or its days would count twice.
            (ReportTarget::Server(server), ReportTarget::Server(new)) => {
                server.certificate == new.certificate
                    && old.name.to_lowercase() == name.to_lowercase()
            }
            _ => false,
        };
        let reporting = match &old {
            Some(old) if is_same(old) => Reporting {
                name: key.map_or(old.name.clone(), |_| name),
                target,
                ..old.clone()
            },
            // Reporting has to be off, so that its last report still arrives.
            Some(old) if old.is_on() => return Err(ServiceError::InvalidInput),
            // Another target can belong to somebody else. It gets a new report that
            // does not refer to the old one and has nothing from before.
            _ => Reporting::new(target, name),
        };
        if let Some(key) = key {
            // First, so that the profile never names a key that was not kept.
            self.secrets.write(&reporting.key_name(), &key.expose())?;
        }
        let id = reporting.id;
        let mut changed = profile.clone();
        changed.reporting = Some(reporting);
        changed.save(&self.config.data_dir)?;
        *profile = changed;
        match old.filter(|old| old.id != id) {
            Some(old) => {
                state.report = Progress::default();
                self.forget_key(&old);
            }
            None => state.report_soon(),
        }
        drop(state);
        self.wake(super::Signal::Refresh);
        Ok(())
    }

    /// The key is of no use without its server. If the credential store fails now,
    /// the administrator can still take the key's access away.
    fn forget_key(&self, reporting: &Reporting) {
        if matches!(reporting.target, ReportTarget::Server(_)) {
            let _ = self.secrets.remove(&reporting.key_name());
        }
    }

    /// Use neither a folder nor a server. Reporting has to be off.
    pub fn forget_report_target(&self) -> Result<(), ServiceError> {
        let mut state = lock(&self.state);
        let Some(profile) = state.profile.as_mut() else {
            return Ok(());
        };
        let Some(old) = profile.reporting.clone() else {
            return Ok(());
        };
        if old.is_on() {
            return Err(ServiceError::InvalidInput);
        }
        let mut changed = profile.clone();
        changed.reporting = None;
        changed.save(&self.config.data_dir)?;
        *profile = changed;
        state.report = Progress::default();
        self.forget_key(&old);
        Ok(())
    }

    /// Turn reporting on under a name, change it, or turn it off. Only usage
    /// from the time in which it is on is ever reported.
    pub fn set_reporting(
        &self,
        enabled: bool,
        name: &str,
        include_tasks: bool,
    ) -> Result<(), ServiceError> {
        let mut state = lock(&self.state);
        let problem = state.problem.unwrap_or(ServiceError::InvalidInput);
        let profile = state.profile.as_mut().ok_or(problem)?;
        let mut changed = profile.clone();
        let reporting = changed.reporting.as_mut().ok_or(problem)?;
        // On a server, the name belongs to the key.
        if matches!(reporting.target, ReportTarget::Folder(_)) {
            if !is_label(name, LONGEST_NAME) {
                return Err(ServiceError::InvalidInput);
            }
            name.clone_into(&mut reporting.name);
        }
        let now = now_ms();
        let was_on = reporting.is_on();
        if enabled && !was_on {
            let oldest = now - (MAX_DAYS + 1) * DAY_MS;
            reporting
                .periods
                .retain(|(_, end)| end.is_none_or(|end| end > oldest));
            if reporting.periods.len() >= MAX_PERIODS {
                return Err(ServiceError::InvalidInput);
            }
            reporting.periods.push((now, None));
        }
        if !enabled && was_on {
            for (start, end) in &mut reporting.periods {
                end.get_or_insert(now.max(*start + 1));
            }
            reporting.unsent = true;
        }
        reporting.include_tasks = include_tasks;
        changed.save(&self.config.data_dir)?;
        *profile = changed;
        state.report_soon();
        drop(state);
        self.wake(super::Signal::Refresh);
        Ok(())
    }

    /// Read every report, which can take long, without holding up anything else.
    fn read_reports(&self, first: Day) -> Result<Folder, ServiceError> {
        let route = {
            let state = lock(&self.state);
            let reporting = state.profile.as_ref().and_then(|p| p.reporting.as_ref());
            let problem = state.problem.unwrap_or(ServiceError::InvalidInput);
            reporting.map(Route::of).ok_or(problem)?
        };
        route.read(first, self.secrets.as_ref())
    }

    /// Add up the reports of everyone over the last days, by person, model and task.
    pub fn company_report(&self, days: i64) -> Result<CompanyView, ServiceError> {
        let first = first_day(days)?;
        let folder = self.read_reports(first)?;
        let people = folder.people.into_iter().map(|person| PersonView {
            name: person.name,
            computers: person.computers,
            model_server: person.model_server,
            reported_at_ms: person.reported_at_ms,
            rows: merge(person.rows, |row| {
                (row.source, row.model.clone(), row.task.clone())
            })
            .into_iter()
            .map(|row| CompanyRow {
                usage: UsageRow::reported(source_name(row.source), row.model, &row.counts),
                task: row.task,
            })
            .collect(),
        });
        Ok(CompanyView {
            from_day: first.to_string(),
            people: people.collect(),
            unreadable: folder.unreadable,
        })
    }

    /// Save the same by day as a new file and return its name.
    pub fn export_company_report(
        &self,
        format: ExportFormat,
        days: i64,
    ) -> Result<String, ServiceError> {
        let directory = self.config.export_dir.as_deref();
        let directory = directory.ok_or(ServiceError::Export)?;
        let first = first_day(days)?;
        let folder = self.read_reports(first)?;
        let row =
            |row: &Row| UsageRow::reported(source_name(row.source), row.model.clone(), &row.counts);
        export::write_company(directory, format, &folder, first, row, now_ms())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reported_time_is_cut_at_days_and_tasks_without_gap_or_overlap() {
        let day = DAY_MS;
        let reported = [(day / 2, 2 * day), (3 * day, 3 * day + 10)];
        let tasks = [
            (0, day / 2 + 5, "A"),
            (day - 5, day + 5, "B"),
            // The clock was set back during B.
            (day + 1, day + 3, "C"),
            (3 * day + 10, 3 * day + 20, "D"),
        ];
        let (pieces, labels) = pieces(&reported, &tasks);
        let named: Vec<_> = (pieces.iter())
            .map(|((from, to), n)| (*from, *to, labels[*n].0, labels[*n].1.as_deref()))
            .collect();
        assert_eq!(
            named,
            [
                (day / 2, day / 2 + 5, 0, Some("A")),
                (day / 2 + 5, day - 5, 0, None),
                (day - 5, day, 0, Some("B")),
                (day, day + 1, 1, Some("B")),
                (day + 1, day + 3, 1, Some("C")),
                (day + 3, day + 5, 1, Some("B")),
                (day + 5, 2 * day, 1, None),
                (3 * day, 3 * day + 10, 3, None),
            ]
        );
    }
}
