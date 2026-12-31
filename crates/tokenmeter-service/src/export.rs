//! Exports of aggregated usage. They hold the same counts as the window, and no
//! identifiers, paths, prompts or responses.
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;

use serde::Deserialize;
use time::OffsetDateTime;
use tokenmeter_report::{Day, Folder, Row};

use crate::profile::EnergyAssumption;
use crate::service::ServiceError;
use crate::view::{TaskView, TotalView, UsageRow, UsageView};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum ExportFormat {
    Csv,
    Json,
}

fn utc(ms: i64) -> String {
    let Ok(t) = OffsetDateTime::from_unix_timestamp(ms.div_euclid(1000)) else {
        return ms.to_string();
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

/// Billionths of a dollar or watt-hour as a decimal, without rounding.
fn billionths(nano: &str) -> String {
    let digits = format!("{nano:0>10}");
    let (whole, fraction) = digits.split_at(digits.len() - 9);
    format!("{whole}.{fraction}")
}

/// A name that the user typed. It is quoted, and a leading sign that a
/// spreadsheet would run as a formula gets an apostrophe in front.
fn typed(text: &str) -> String {
    let formula = text.starts_with(['=', '+', '-', '@']);
    let sign = if formula { "'" } else { "" };
    format!("\"{sign}{}\"", text.replace('"', "\"\""))
}

/// The columns of `usage_cells`.
fn usage_columns(out: &mut String) {
    out.push_str("source,model,requests,incomplete,excluded");
    for name in [
        "input",
        "output",
        "cache_read",
        "cache_write",
        "reasoning",
        "total",
    ] {
        let _ = write!(out, ",{name}_tokens,{name}_unknown_requests");
    }
    out.push_str(",api_list_price_usd,api_price_at_least_requests,api_price_unknown_requests");
}

const CLOUD_COLUMNS: &str =
    ",cloud_energy_assumed_low_wh,cloud_energy_assumed_high_wh,cloud_energy_unknown_requests";

/// Source names are fixed, and model names allow only letters, digits and
/// `_ - . / :`, so none needs quoting or can start a spreadsheet formula.
fn usage_cells(out: &mut String, row: &UsageRow) {
    let source = serde_json::to_value(row.source).unwrap_or_default();
    let _ = write!(
        out,
        "{},{},{},{},{}",
        source.as_str().unwrap_or_default(),
        row.model.as_deref().unwrap_or_default(),
        row.requests,
        row.incomplete,
        row.excluded
    );
    let totals: [&TotalView; 6] = [
        &row.input,
        &row.output,
        &row.cache_read,
        &row.cache_write,
        &row.reasoning,
        &row.total,
    ];
    for total in totals {
        // An empty cell is unknown. Zero is only ever a reported zero.
        let _ = write!(
            out,
            ",{},{}",
            total.known.as_deref().unwrap_or_default(),
            total.unknown_events
        );
    }
    // Empty for a model that ran on this computer.
    match &row.list_cost {
        Some(cost) => {
            let usd = cost.nano_usd.as_deref().map(billionths).unwrap_or_default();
            let _ = write!(out, ",{usd},{},{}", cost.at_least, cost.unpriced);
        }
        None => out.push_str(",,,"),
    }
}

/// The cells of `CLOUD_COLUMNS`.
fn cloud_cells(out: &mut String, row: &UsageRow) {
    match &row.cloud_energy {
        Some(energy) if energy.estimated > 0 => {
            let low = billionths(&energy.low_nanowatt_hours);
            let high = billionths(&energy.high_nanowatt_hours);
            let _ = write!(out, ",{low},{high},{}", energy.left_out);
        }
        Some(energy) => {
            let _ = write!(out, ",,,{}", energy.left_out);
        }
        None => out.push_str(",,,"),
    }
}

fn csv(view: &UsageView) -> String {
    let mut out = String::from("period_start_utc,period_end_utc,");
    usage_columns(&mut out);
    out.push_str(CLOUD_COLUMNS);
    out.push_str("\r\n");
    for row in &view.rows {
        let (start, end) = row.bucket.map_or_else(Default::default, |b| {
            (utc(view.boundaries[b]), utc(view.boundaries[b + 1]))
        });
        let _ = write!(out, "{start},{end},");
        usage_cells(&mut out, row);
        cloud_cells(&mut out, row);
        out.push_str("\r\n");
    }
    out
}

fn json(
    view: &UsageView,
    assumptions: &[EnergyAssumption],
    now_ms: i64,
) -> Result<String, ServiceError> {
    pretty(&serde_json::json!({
        "format": "tokenmeter-usage",
        "version": 1,
        "exportedAt": utc(now_ms),
        "note": "A null count is unknown. unknownEvents counts requests that did not report it. listCost is an estimate at published API list prices, not a bill. It is null for models that ran on this computer. cloudEnergy is not measured. It follows energyAssumptions, which the user entered in watt-hours per 1,000 tokens.",
        "energyAssumptions": assumptions,
        "usage": view,
    }))
}

fn pretty(value: &serde_json::Value) -> Result<String, ServiceError> {
    serde_json::to_string_pretty(value).map_err(|_| ServiceError::Storage)
}

/// One line for each source and model of a task, and one without them for a
/// task in which nothing was recorded.
fn tasks_csv(tasks: &[TaskView]) -> String {
    let mut out = String::from("task,started_utc,stopped_utc,periods,seconds,");
    usage_columns(&mut out);
    out.push_str(CLOUD_COLUMNS);
    let empty = ",".repeat(out.bytes().filter(|b| *b == b',').count() - 5);
    out.push_str("\r\n");
    for task in tasks {
        let stopped = task.stopped_ms.map(utc).unwrap_or_default();
        let start = format!(
            "{},{},{stopped},{},{},",
            typed(&task.name),
            utc(task.started_ms),
            task.periods,
            task.seconds
        );
        for row in &task.rows {
            out.push_str(&start);
            usage_cells(&mut out, row);
            cloud_cells(&mut out, row);
            out.push_str("\r\n");
        }
        if task.rows.is_empty() {
            let _ = write!(out, "{start}{empty}\r\n");
        }
    }
    out
}

pub(crate) fn write_tasks(
    directory: &Path,
    format: ExportFormat,
    tasks: &[TaskView],
    assumptions: &[EnergyAssumption],
    now_ms: i64,
) -> Result<String, ServiceError> {
    let content = match format {
        ExportFormat::Csv => tasks_csv(tasks),
        ExportFormat::Json => pretty(&serde_json::json!({
            "format": "tokenmeter-tasks",
            "version": 1,
            "exportedAt": utc(now_ms),
            "note": "A task covers everything recorded on this computer between its start and stop, including other work at the same time. A null count is unknown. listCost is an estimate at published API list prices, not a bill. energy was measured on this computer. cloudEnergy follows energyAssumptions and is not measured.",
            "energyAssumptions": assumptions,
            "tasks": tasks,
        }))?,
    };
    save(directory, "tasks", format, &content, now_ms)
}

/// Save every report in the shared folder by day. `row` turns the counts of a
/// report into the cells that all exports share.
pub(crate) fn write_company(
    directory: &Path,
    format: ExportFormat,
    folder: &Folder,
    first: Day,
    row: impl Fn(&Row) -> UsageRow,
    now_ms: i64,
) -> Result<String, ServiceError> {
    let content = match format {
        ExportFormat::Csv => {
            let mut out = String::from("day_utc,person,task,");
            usage_columns(&mut out);
            out.push_str("\r\n");
            for person in &folder.people {
                let name = typed(&person.name);
                for counts in &person.rows {
                    let task = counts.task.as_deref().map(typed).unwrap_or_default();
                    let _ = write!(out, "{},{name},{task},", counts.day);
                    usage_cells(&mut out, &row(counts));
                    out.push_str("\r\n");
                }
            }
            out
        }
        ExportFormat::Json => pretty(&serde_json::json!({
            "format": "tokenmeter-company",
            "version": 1,
            "exportedAt": utc(now_ms),
            "note": "Each installation reports its own counts, by day in UTC, under the name entered there. TokenMeter cannot check them. A null count is unknown. listCost is an estimate at published API list prices, not a bill.",
            "fromDay": first,
            "unreadableReports": folder.unreadable,
            "people": folder.people,
        }))?,
    };
    save(directory, "company", format, &content, now_ms)
}

/// Write a new file and return its name. An existing file is never replaced.
pub(crate) fn write(
    directory: &Path,
    format: ExportFormat,
    view: &UsageView,
    assumptions: &[EnergyAssumption],
    now_ms: i64,
) -> Result<String, ServiceError> {
    let content = match format {
        ExportFormat::Csv => csv(view),
        ExportFormat::Json => json(view, assumptions, now_ms)?,
    };
    save(directory, "usage", format, &content, now_ms)
}

fn save(
    directory: &Path,
    kind: &str,
    format: ExportFormat,
    content: &str,
    now_ms: i64,
) -> Result<String, ServiceError> {
    let extension = match format {
        ExportFormat::Csv => "csv",
        ExportFormat::Json => "json",
    };
    let stamp = utc(now_ms).replace([':', 'Z'], "").replace('T', "-");
    for attempt in 1..=20 {
        let suffix = if attempt == 1 {
            String::new()
        } else {
            format!("-{attempt}")
        };
        let name = format!("tokenmeter-{kind}-{stamp}{suffix}.{extension}");
        let mut options = OpenOptions::new();
        match options
            .write(true)
            .create_new(true)
            .open(directory.join(&name))
        {
            Ok(mut file) => {
                return file
                    .write_all(content.as_bytes())
                    .and_then(|()| file.sync_all())
                    .map(|()| name)
                    .map_err(|_| ServiceError::Export);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => break,
        }
    }
    Err(ServiceError::Export)
}
