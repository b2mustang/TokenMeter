//! What the desktop window receives. Counts travel as decimal strings, because
//! JavaScript numbers are not exact at every size. Unknown is never zero.
use serde::{Deserialize, Serialize};
use tokenmeter_core::usage_store::{MetricTotal, UsageSummary};

use crate::allowance::AllowanceWindow;
use crate::profile::SourceName;
use crate::service::ServiceError;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceState {
    Off,
    Active,
    Importing,
    Paused,
    /// The tool's log folder does not exist on this computer.
    FolderMissing,
    /// The tool that this source asks is not installed.
    ToolMissing,
    /// No readable sensor, or a sign-in for which Codex reports no limits.
    Unsupported,
    Error,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayView {
    pub running: bool,
    pub address: String,
    pub runtime: String,
    pub refused: u64,
    pub unread: u64,
    pub unreachable: u64,
    pub lost: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaSetup {
    /// The Claude Code status line command, for the user to add. None when the
    /// helper is not installed next to the application.
    pub command: Option<String>,
    /// The collector's own sanitized reading. None before the first callback.
    pub reading: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceView {
    pub name: SourceName,
    pub state: SourceState,
    pub last_success_ms: Option<i64>,
    pub files_remaining: usize,
    pub files_failed: u64,
    pub files_compressed: u64,
    pub files_without_usage: u64,
    pub lines_rejected: u64,
    pub lines_oversized: u64,
    pub gateway: Option<GatewayView>,
    pub quota: Option<QuotaSetup>,
    /// What Codex reported last. Empty if this account has no such limits.
    pub limits: Vec<LimitView>,
    /// Sensor components that currently answer.
    pub sensors: Vec<SensorView>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitView {
    pub limit: String,
    pub name: Option<String>,
    pub window_minutes: Option<i64>,
    /// Percentage points times 10,000.
    pub used_scale4: i64,
    pub reset_at_ms: Option<i64>,
    pub received_at_ms: i64,
    /// No longer the current value: too old, or the window has been reset.
    pub stale: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SensorView {
    pub component: &'static str,
    pub power_milliwatts: Option<i64>,
    pub readable: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    /// Why nothing is collected, whatever the state of each source.
    pub problem: Option<ServiceError>,
    pub paused: bool,
    pub sources: Vec<SourceView>,
}

/// For the tray menu, which the desktop writes itself.
#[derive(Clone, Debug)]
pub struct QuickView {
    pub problem: Option<ServiceError>,
    pub paused: bool,
    pub any_enabled: bool,
    pub allowances: Vec<AllowanceWindow>,
    pub sensors: Vec<SensorView>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TotalView {
    /// None when no included event reported this count.
    pub known: Option<String>,
    pub unknown_events: usize,
}

impl From<&MetricTotal> for TotalView {
    fn from(total: &MetricTotal) -> Self {
        Self {
            known: total.known_sum.map(|n| n.to_string()),
            unknown_events: total.unknown_events,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRow {
    pub source: SourceName,
    pub model: Option<String>,
    /// Index of the time bucket. None when the event has no known time.
    pub bucket: Option<usize>,
    pub requests: usize,
    pub incomplete: usize,
    /// Left out of every total because copies disagree or may be duplicates.
    pub excluded: usize,
    pub input: TotalView,
    pub output: TotalView,
    pub cache_read: TotalView,
    pub cache_write: TotalView,
    pub reasoning: TotalView,
    pub total: TotalView,
}

impl UsageRow {
    pub(crate) fn new(
        source: SourceName,
        model: Option<String>,
        bucket: Option<usize>,
        summary: &UsageSummary,
    ) -> Self {
        Self {
            source,
            model,
            bucket,
            requests: summary.included_events,
            incomplete: summary.incomplete_events,
            excluded: summary.canonical_events - summary.included_events,
            input: (&summary.input).into(),
            output: (&summary.output).into(),
            cache_read: (&summary.cache_read).into(),
            cache_write: (&summary.cache_write).into(),
            reasoning: (&summary.reasoning).into(),
            total: (&summary.total).into(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageView {
    pub boundaries: Vec<i64>,
    pub rows: Vec<UsageRow>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CostView {
    pub currency: String,
    pub micros: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnergyView {
    /// Stable within one reply. Sensors in one group must not be added.
    pub sensor: usize,
    pub group: usize,
    pub kind: String,
    pub bucket: usize,
    pub microwatt_hours: String,
    pub covered_seconds: i64,
    pub costs: Vec<CostView>,
    pub unpriced_microwatt_hours: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RateSeriesName {
    Local,
    Cloud,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TaxName {
    Included,
    Excluded,
    Unknown,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RateInput {
    pub series: RateSeriesName,
    pub currency: String,
    /// Price per kWh as a plain decimal, such as `0.15`.
    pub price_per_kwh: String,
    pub taxes: TaxName,
    /// When the price began to apply. Now, if absent.
    #[serde(default)]
    pub from_ms: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RateView {
    pub series: RateSeriesName,
    pub currency: String,
    pub micros_per_kwh: String,
    pub from_ms: i64,
    pub taxes: TaxName,
}
