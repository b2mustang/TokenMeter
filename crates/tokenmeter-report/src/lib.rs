//! Token counts of one person on one computer, as a file for a company's closed
//! network. A report has counts by day, source, model and, if the person allows
//! it, task. It never has a prompt, a reply, a path or an account identifier.
//!
//! Each installation replaces its own file as a whole, so nothing counts twice.
//! A reader trusts no file: everyone who may write to the folder can put
//! anything into it.
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use time::{Date, Month, OffsetDateTime};
use uuid::Uuid;

const FORMAT: &str = "tokenmeter-report";
const VERSION: u32 = 1;
const PREFIX: &str = "tokenmeter-report-";
const SUFFIX: &str = ".json";
/// A report covers at most this many days, today included.
pub const MAX_DAYS: i64 = 400;
/// A writer leaves out its oldest rows beyond this.
pub const MAX_ROWS: usize = 20_000;
pub const MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Far more than one company page can show. Reports beyond this are left out.
pub const MAX_REPORTS: usize = 5_000;
/// Keeps the reports of others from filling the memory of the reader. It is
/// enough for 500 people with five models each on every day of a year.
const MAX_ROWS_IN_ALL: usize = 1_000_000;
pub const LONGEST_NAME: usize = 80;
const LONGEST_MODEL: usize = 200;
/// JavaScript and many spreadsheets read larger numbers inexactly.
const MAX_COUNT: u64 = (1 << 53) - 1;
/// The last moment that a JavaScript date can hold.
const MAX_INSTANT_MS: i64 = 8_640_000_000_000_000;

/// Fit to show as one line.
pub fn is_label(text: &str, longest: usize) -> bool {
    (1..=longest).contains(&text.chars().count())
        && text.trim() == text
        && !text.chars().any(char::is_control)
}

/// A model name that can be part of a report.
pub fn is_model(text: &str) -> bool {
    text.len() <= LONGEST_MODEL
        && text.starts_with(|c: char| c.is_ascii_alphanumeric())
        && (text.bytes()).all(|b| b.is_ascii_alphanumeric() || b"_-./:".contains(&b))
}

/// A day in UTC, written as `2026-12-31`.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Day(Date);

impl Day {
    pub fn of(ms: i64) -> Option<Self> {
        let time = OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)).ok()?;
        (0..=9999).contains(&time.year()).then(|| Self(time.date()))
    }

    pub fn parse(text: &str) -> Option<Self> {
        let digits = |range: std::ops::Range<usize>| {
            let part = text.get(range)?;
            let plain = part.bytes().all(|b| b.is_ascii_digit());
            plain.then(|| part.parse::<u16>().ok()).flatten()
        };
        if text.len() != 10 || text.get(4..5) != Some("-") || text.get(7..8) != Some("-") {
            return None;
        }
        let month = Month::try_from(u8::try_from(digits(5..7)?).ok()?).ok()?;
        let day = u8::try_from(digits(8..10)?).ok()?;
        let date = Date::from_calendar_date(i32::from(digits(0..4)?), month, day);
        date.ok().map(Self)
    }
}

impl fmt::Display for Day {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (year, month, day) = self.0.to_calendar_date();
        write!(f, "{year:04}-{:02}-{day:02}", u8::from(month))
    }
}

impl Serialize for Day {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Day {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| de::Error::custom("not a day"))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    ClaudeHistory,
    CodexHistory,
    Ollama,
    LmStudio,
}

/// One kind of token. `known` is null if no request reported it, which is not
/// the same as zero.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Count {
    pub known: Option<u64>,
    pub unknown_requests: u64,
}

impl Count {
    fn add(&mut self, other: Self) {
        self.known = match (self.known, other.known) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (a, b) => a.or(b),
        };
        self.unknown_requests = self.unknown_requests.saturating_add(other.unknown_requests);
    }
}

/// What the requests would have cost through the API at list prices.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cost {
    /// Billionths of a US dollar. Null if no request has a known price.
    pub nano_usd: Option<u64>,
    pub priced: u64,
    pub at_least: u64,
    pub unpriced: u64,
}

impl Cost {
    fn add(&mut self, other: Self) {
        self.nano_usd = match (self.nano_usd, other.nano_usd) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (a, b) => a.or(b),
        };
        self.priced = self.priced.saturating_add(other.priced);
        self.at_least = self.at_least.saturating_add(other.at_least);
        self.unpriced = self.unpriced.saturating_add(other.unpriced);
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Counts {
    pub requests: u64,
    pub incomplete: u64,
    /// Left out of every total because copies disagree or may be duplicates.
    pub excluded: u64,
    pub input: Count,
    pub output: Count,
    pub cache_read: Count,
    pub cache_write: Count,
    pub reasoning: Count,
    pub total: Count,
    /// Null for a model that ran on the company's own computers.
    pub list_cost: Option<Cost>,
}

impl Counts {
    pub fn add(&mut self, other: &Self) {
        self.requests = self.requests.saturating_add(other.requests);
        self.incomplete = self.incomplete.saturating_add(other.incomplete);
        self.excluded = self.excluded.saturating_add(other.excluded);
        self.input.add(other.input);
        self.output.add(other.output);
        self.cache_read.add(other.cache_read);
        self.cache_write.add(other.cache_write);
        self.reasoning.add(other.reasoning);
        self.total.add(other.total);
        self.list_cost = match (self.list_cost, other.list_cost) {
            (Some(mut a), Some(b)) => {
                a.add(b);
                Some(a)
            }
            (a, b) => a.or(b),
        };
    }

    fn is_valid(&self) -> bool {
        let kinds = [
            self.input,
            self.output,
            self.cache_read,
            self.cache_write,
            self.reasoning,
            self.total,
        ];
        let cost = self.list_cost.unwrap_or_default();
        kinds
            .iter()
            .flat_map(|kind| [kind.known.unwrap_or(0), kind.unknown_requests])
            .chain([self.requests, self.incomplete, self.excluded])
            .chain([cost.nano_usd.unwrap_or(0), cost.priced])
            .chain([cost.at_least, cost.unpriced])
            .all(|n| n <= MAX_COUNT)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Row {
    pub day: Day,
    pub source: Source,
    /// Null if the source did not report one.
    pub model: Option<String>,
    /// Null outside tasks, or if the person does not report them.
    pub task: Option<String>,
    pub counts: Counts,
}

/// Who counted.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    /// The TokenMeter on a person's computer.
    Computer,
    /// The company's gateway in front of a shared model server.
    ModelServer,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Report {
    format: String,
    version: u32,
    /// A random number for this installation. It says nothing about the person
    /// or the computer.
    pub id: Uuid,
    pub origin: Origin,
    /// As the person or the company entered it.
    pub name: String,
    pub reported_at_ms: i64,
    pub rows: Vec<Row>,
}

impl Report {
    /// Keeps the newest rows if there are too many. None if a value cannot be
    /// part of a report.
    pub fn new(id: Uuid, name: String, reported_at_ms: i64, mut rows: Vec<Row>) -> Option<Self> {
        rows.sort_by_key(|row| row.day);
        rows.drain(..rows.len().saturating_sub(MAX_ROWS));
        let report = Self {
            format: FORMAT.into(),
            version: VERSION,
            id,
            origin: Origin::Computer,
            name,
            reported_at_ms,
            rows,
        };
        report.is_valid().then_some(report)
    }

    /// Read a report that anyone could have written.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let report: Self = serde_json::from_slice(bytes).ok()?;
        report.is_valid().then_some(report)
    }

    /// Read one report of a folder. None if it is damaged, too large or not a
    /// plain file.
    pub fn read(folder: &Path, id: Uuid) -> Option<Self> {
        let path = folder.join(file_name(id));
        // Not a link, a device or a folder.
        if !fs::symlink_metadata(&path).ok()?.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        let file = File::open(&path).ok()?;
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > MAX_BYTES {
            return None;
        }
        // A renamed copy of a report must not count a second time.
        Self::parse(&bytes).filter(|report| report.id == id)
    }

    fn is_valid(&self) -> bool {
        let row = |row: &Row| {
            row.model.as_deref().is_none_or(is_model)
                && (row.task.as_deref()).is_none_or(|t| is_label(t, LONGEST_NAME))
                && row.counts.is_valid()
        };
        self.format == FORMAT
            && self.version == VERSION
            && is_label(&self.name, LONGEST_NAME)
            && (0..=MAX_INSTANT_MS).contains(&self.reported_at_ms)
            && self.rows.len() <= MAX_ROWS
            && self.rows.iter().all(row)
    }

    /// Replace this installation's file in the folder. A crash or a lost
    /// connection leaves the old or the new report, never a part of one.
    pub fn write(&self, folder: &Path) -> io::Result<()> {
        let content = serde_json::to_vec(self)?;
        if content.len() as u64 > MAX_BYTES {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        // A new name each time. Others may write here too, and a link that waits
        // under a known name could lead to one of this person's own files.
        let temporary = folder.join(format!("{PREFIX}{}.{}.new", self.id, Uuid::new_v4()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        let written = file.write_all(&content).and_then(|()| file.sync_all());
        drop(file);
        let replaced =
            written.and_then(|()| fs::rename(&temporary, folder.join(file_name(self.id))));
        if replaced.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        replaced
    }
}

/// The name of a report's file in any folder.
pub fn file_name(id: Uuid) -> String {
    format!("{PREFIX}{id}{SUFFIX}")
}

/// The usage reported under one name, from one or more computers.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub name: String,
    pub computers: usize,
    /// Whether a shared model server also counted for this person.
    pub model_server: bool,
    /// When the newest of the reports was written, by that computer's clock.
    pub reported_at_ms: i64,
    /// In order of day, source, model and task, with no two alike.
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Folder {
    /// In order of name.
    pub people: Vec<Person>,
    /// Report files that are damaged, too large, of another version or too many.
    pub unreadable: usize,
}

/// Rows that differ only in what the key leaves out become one.
pub fn merge<K: Ord>(rows: impl IntoIterator<Item = Row>, key: impl Fn(&Row) -> K) -> Vec<Row> {
    let mut merged = BTreeMap::<K, Row>::new();
    for row in rows {
        match merged.entry(key(&row)) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(row);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                entry.get_mut().counts.add(&row.counts);
            }
        }
    }
    merged.into_values().collect()
}

/// Adds up reports by person, wherever they come from.
pub struct Collection {
    first: Day,
    people: BTreeMap<String, Person>,
    reports: usize,
    rows: usize,
    unreadable: usize,
}

impl Collection {
    /// Only what was used from the given day on counts.
    pub fn new(first: Day) -> Self {
        Self {
            first,
            people: BTreeMap::new(),
            reports: 0,
            rows: 0,
            unreadable: 0,
        }
    }

    /// Whether any further report would be left out.
    pub fn is_full(&self) -> bool {
        self.reports >= MAX_REPORTS
    }

    /// None stands for a report that could not be read.
    pub fn add(&mut self, report: Option<Report>) {
        let Some(mut report) = report.filter(|_| !self.is_full()) else {
            self.unreadable += 1;
            return;
        };
        report.rows.retain(|row| row.day >= self.first);
        if self.rows + report.rows.len() > MAX_ROWS_IN_ALL {
            self.unreadable += 1;
            return;
        }
        self.reports += 1;
        self.rows += report.rows.len();
        let person = self
            .people
            .entry(report.name.to_lowercase())
            .or_insert_with(|| Person {
                name: report.name,
                computers: 0,
                model_server: false,
                reported_at_ms: 0,
                rows: Vec::new(),
            });
        match report.origin {
            Origin::Computer => person.computers += 1,
            Origin::ModelServer => person.model_server = true,
        }
        person.reported_at_ms = person.reported_at_ms.max(report.reported_at_ms);
        person.rows.extend(report.rows);
    }

    pub fn finish(self) -> Folder {
        let mut people: Vec<_> = self.people.into_values().collect();
        for person in &mut people {
            let rows = std::mem::take(&mut person.rows);
            person.rows = merge(rows, |row| {
                (row.day, row.source, row.model.clone(), row.task.clone())
            });
        }
        Folder {
            people,
            unreadable: self.unreadable,
        }
    }
}

/// The reports in a folder. Other files are ignored, such as the copies that a
/// synchronized folder makes in a conflict.
pub fn report_ids(folder: &Path) -> io::Result<Vec<Uuid>> {
    let mut ids = Vec::new();
    for entry in fs::read_dir(folder)? {
        let file = entry?.file_name();
        let id = file
            .to_str()
            .and_then(|f| f.strip_prefix(PREFIX)?.strip_suffix(SUFFIX));
        let id = id.and_then(|id| Uuid::parse_str(id).ok());
        ids.extend(id.filter(|id| file == *file_name(*id)));
    }
    Ok(ids)
}

/// Add up every report in the folder from the given day on.
pub fn read_folder(folder: &Path, first: Day) -> io::Result<Folder> {
    let mut collection = Collection::new(first);
    for id in report_ids(folder)? {
        let readable = !collection.is_full();
        collection.add(readable.then(|| Report::read(folder, id)).flatten());
    }
    Ok(collection.finish())
}
