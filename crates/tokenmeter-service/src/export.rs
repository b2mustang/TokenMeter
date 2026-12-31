//! Exports of aggregated usage. They hold the same counts as the window, and no
//! identifiers, paths, prompts or responses.
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;

use serde::Deserialize;
use time::OffsetDateTime;

use crate::profile::EnergyAssumption;
use crate::service::ServiceError;
use crate::view::{TotalView, UsageView};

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

/// Source names are fixed, and model names allow only letters, digits and
/// `_ - . /`, so no field needs quoting or can start a spreadsheet formula.
fn csv(view: &UsageView) -> String {
    let mut out =
        String::from("period_start_utc,period_end_utc,source,model,requests,incomplete,excluded");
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
    out.push_str(
        ",api_list_price_usd,api_price_at_least_requests,api_price_unknown_requests\
         ,cloud_energy_assumed_low_wh,cloud_energy_assumed_high_wh,cloud_energy_unknown_requests",
    );
    out.push_str("\r\n");
    for row in &view.rows {
        let (start, end) = row.bucket.map_or_else(Default::default, |b| {
            (utc(view.boundaries[b]), utc(view.boundaries[b + 1]))
        });
        let source = serde_json::to_value(row.source).unwrap_or_default();
        let _ = write!(
            out,
            "{start},{end},{},{},{},{},{}",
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
        out.push_str("\r\n");
    }
    out
}

fn json(
    view: &UsageView,
    assumptions: &[EnergyAssumption],
    now_ms: i64,
) -> Result<String, ServiceError> {
    serde_json::to_string_pretty(&serde_json::json!({
        "format": "tokenmeter-usage",
        "version": 1,
        "exportedAt": utc(now_ms),
        "note": "A null count is unknown. unknownEvents counts requests that did not report it. listCost is an estimate at published API list prices, not a bill. It is null for models that ran on this computer. cloudEnergy is not measured. It follows energyAssumptions, which the user entered in watt-hours per 1,000 tokens.",
        "energyAssumptions": assumptions,
        "usage": view,
    }))
    .map_err(|_| ServiceError::Storage)
}

/// Write a new file and return its name. An existing file is never replaced.
pub(crate) fn write(
    directory: &Path,
    format: ExportFormat,
    view: &UsageView,
    assumptions: &[EnergyAssumption],
    now_ms: i64,
) -> Result<String, ServiceError> {
    let (content, extension) = match format {
        ExportFormat::Csv => (csv(view), "csv"),
        ExportFormat::Json => (json(view, assumptions, now_ms)?, "json"),
    };
    let stamp = utc(now_ms).replace([':', 'Z'], "").replace('T', "-");
    for attempt in 1..=20 {
        let suffix = if attempt == 1 {
            String::new()
        } else {
            format!("-{attempt}")
        };
        let name = format!("tokenmeter-usage-{stamp}{suffix}.{extension}");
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
