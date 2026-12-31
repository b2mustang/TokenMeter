//! Reports for a company's closed network, through a folder that everyone there
//! can reach. Writing one is off until the user turns it on under a name.
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::Duration;

use tokenmeter_core::storage::StoreError;
use tokenmeter_core::tasks;
use tokenmeter_core::usage_store::{MetricTotal, UsageGroup};
use tokenmeter_report::{
    Cost, Count, Counts, Day, LONGEST_NAME, MAX_DAYS, Report, Row, Source, is_label, merge,
    read_folder,
};
use uuid::Uuid;

use super::{Service, ServiceError, State, Worker, is_due, lock, now_ms};
use crate::export::{self, ExportFormat};
use crate::profile::{Reporting, SourceName};
use crate::view::{CompanyRow, CompanyView, PersonView, ReportingView, UsageRow};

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
    failing: bool,
}

/// A report on its way. A folder in the network can take long to answer, so this
/// has its own thread, and there is never more than one.
pub(super) type Writing = JoinHandle<(Uuid, bool)>;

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

    /// The next report and its folder, if one is due.
    fn next_report(&mut self, now: i64) -> Option<(PathBuf, Report)> {
        let reporting = self.profile.as_ref()?.reporting.as_ref()?;
        if !(reporting.is_on() || reporting.unsent)
            || !is_due(self.report.started_ms, REPORT_EVERY, now)
        {
            return None;
        }
        self.report.started_ms = Some(now);
        let name = reporting.name.clone();
        let (id, folder) = (reporting.id, PathBuf::from(&reporting.folder));
        let report = (self.report_rows(now).ok())
            .and_then(|rows| Report::new(id, name, now.max(0), rows))
            .map(|report| (folder, report));
        self.report.failing |= report.is_none();
        report
    }

    fn reported(&mut self, id: Uuid, written: bool) {
        let reporting = self.profile.as_mut().and_then(|p| p.reporting.as_mut());
        // The user may have chosen another folder in the meantime.
        let Some(reporting) = reporting.filter(|r| r.id == id) else {
            return;
        };
        self.report.failing = !written;
        if written {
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
            && let Ok((id, written)) = done.join()
        {
            lock(&self.state).reported(id, written);
        }
        if self.report.is_some() {
            return;
        }
        let Some((folder, report)) = lock(&self.state).next_report(now_ms()) else {
            return;
        };
        self.report = std::thread::Builder::new()
            .name("tokenmeter-report".into())
            .spawn(move || (report.id, report.write(&folder).is_ok()))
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
        ReportingView {
            folder: reporting.map(|r| r.folder.clone()),
            name: reporting.map(|r| r.name.clone()).unwrap_or_default(),
            enabled: reporting.is_some_and(Reporting::is_on),
            include_tasks: reporting.is_some_and(|r| r.include_tasks),
            written_ms: state.report.written_ms,
            failing: state.report.failing,
        }
    }

    /// Use this shared folder, or none. The caller lets the user choose it in a
    /// dialog of the system. Reporting has to be off, so that its last report
    /// still reaches the old folder.
    pub fn set_report_folder(&self, folder: Option<&Path>) -> Result<(), ServiceError> {
        let folder = match folder {
            // Before the state is locked, because a network can take long to answer.
            Some(path) if path.is_absolute() && path.is_dir() => {
                Some(path.to_str().ok_or(ServiceError::ReportFolder)?.to_owned())
            }
            Some(_) => return Err(ServiceError::ReportFolder),
            None => None,
        };
        let mut state = lock(&self.state);
        if state.profile.is_none() {
            if folder.is_none() {
                return Ok(());
            }
            state.prepare(&self.config.data_dir, self.secrets.as_ref())?;
        }
        let problem = state.problem.unwrap_or(ServiceError::Storage);
        let profile = state.profile.as_mut().ok_or(problem)?;
        let old = profile.reporting.as_ref();
        if old.is_some_and(Reporting::is_on) {
            return Err(ServiceError::InvalidInput);
        }
        if old.map(|r| &r.folder) == folder.as_ref() {
            return Ok(());
        }
        let mut changed = profile.clone();
        // Another folder can belong to somebody else. It gets a new report that
        // does not refer to the old one and has nothing from before.
        changed.reporting = folder.map(Reporting::new);
        changed.save(&self.config.data_dir)?;
        *profile = changed;
        state.report = Progress::default();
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
        if !is_label(name, LONGEST_NAME) {
            return Err(ServiceError::InvalidInput);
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
        reporting.name = name.to_owned();
        reporting.include_tasks = include_tasks;
        changed.save(&self.config.data_dir)?;
        *profile = changed;
        state.report_soon();
        drop(state);
        self.wake(super::Signal::Refresh);
        Ok(())
    }

    fn report_folder(&self) -> Result<PathBuf, ServiceError> {
        let state = lock(&self.state);
        let profile = state.profile.as_ref();
        let folder = profile.and_then(|p| Some(PathBuf::from(&p.reporting.as_ref()?.folder)));
        folder.ok_or(state.problem.unwrap_or(ServiceError::InvalidInput))
    }

    /// Add up the reports in the shared folder over the last days, by person,
    /// model and task. This reads the network without holding up anything else.
    pub fn company_report(&self, days: i64) -> Result<CompanyView, ServiceError> {
        let first = first_day(days)?;
        let folder =
            read_folder(&self.report_folder()?, first).map_err(|_| ServiceError::ReportFolder)?;
        let people = folder.people.into_iter().map(|person| PersonView {
            name: person.name,
            computers: person.computers,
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
        let folder =
            read_folder(&self.report_folder()?, first).map_err(|_| ServiceError::ReportFolder)?;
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
