//! What the desktop window receives. Counts travel as decimal strings, because
//! JavaScript numbers are not exact at every size. Unknown is never zero.
use serde::{Deserialize, Serialize};
use tokenmeter_core::energy::CloudEnergy;
use tokenmeter_core::pricing::ListCost;
use tokenmeter_core::usage_store::{MetricTotal, UsageGroup};
use uuid::Uuid;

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
    pub task: Option<RunningTask>,
    pub sources: Vec<SourceView>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningTask {
    pub name: String,
    pub started_ms: i64,
}

/// For the tray menu, which the desktop writes itself.
#[derive(Clone, Debug)]
pub struct QuickView {
    pub problem: Option<ServiceError>,
    pub paused: bool,
    pub any_enabled: bool,
    pub task: Option<RunningTask>,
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

/// What requests would have cost through the API, at published list prices.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListCostView {
    /// Billionths of a US dollar. None when no request has a known price.
    pub nano_usd: Option<String>,
    pub priced: usize,
    /// Priced requests that may have cost more, because the record leaves out
    /// how a cache write was priced.
    pub at_least: usize,
    pub unpriced: usize,
}

impl From<&ListCost> for ListCostView {
    fn from(cost: &ListCost) -> Self {
        Self {
            nano_usd: (cost.priced > 0).then(|| cost.nano_usd.to_string()),
            priced: cost.priced,
            at_least: cost.at_least,
            unpriced: cost.unpriced,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CostRangeView {
    pub currency: String,
    pub low_micros: String,
    pub high_micros: String,
}

/// Energy of cloud requests by the user's own assumption. Never a measurement.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudEnergyView {
    /// Billionths of a watt-hour.
    pub low_nanowatt_hours: String,
    pub high_nanowatt_hours: String,
    pub estimated: usize,
    pub left_out: usize,
    /// At the user's cloud rate. The provider pays for this energy.
    pub costs: Vec<CostRangeView>,
    pub without_rate: usize,
}

impl From<&CloudEnergy> for CloudEnergyView {
    fn from(energy: &CloudEnergy) -> Self {
        Self {
            low_nanowatt_hours: energy.low_nwh.to_string(),
            high_nanowatt_hours: energy.high_nwh.to_string(),
            estimated: energy.estimated,
            left_out: energy.left_out,
            costs: (energy.costs.iter())
                .map(|cost| CostRangeView {
                    currency: cost.currency.code().to_owned(),
                    low_micros: cost.low_micros.to_string(),
                    high_micros: cost.high_micros.to_string(),
                })
                .collect(),
            without_rate: energy.without_rate,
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
    /// None when the model ran on this computer.
    pub list_cost: Option<ListCostView>,
    /// None when the model ran on this computer, or without any assumption.
    pub cloud_energy: Option<CloudEnergyView>,
}

impl UsageRow {
    pub(crate) fn new(source: SourceName, group: UsageGroup) -> Self {
        let summary = &group.summary;
        Self {
            source,
            model: group.model,
            bucket: group.bucket,
            requests: summary.included_events,
            incomplete: summary.incomplete_events,
            excluded: summary.canonical_events - summary.included_events,
            input: (&summary.input).into(),
            output: (&summary.output).into(),
            cache_read: (&summary.cache_read).into(),
            cache_write: (&summary.cache_write).into(),
            reasoning: (&summary.reasoning).into(),
            total: (&summary.total).into(),
            list_cost: group.list_cost.as_ref().map(Into::into),
            cloud_energy: group.cloud_energy.as_ref().map(Into::into),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageView {
    pub boundaries: Vec<i64>,
    /// The day on which the list prices were read, as YYYY-MM-DD.
    pub prices_checked_on: &'static str,
    pub rows: Vec<UsageRow>,
}

/// What was recorded on this computer while a task was running, whoever or
/// whatever caused it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskView {
    pub id: Uuid,
    pub name: String,
    pub running: bool,
    /// The first start and the last stop.
    pub started_ms: i64,
    pub stopped_ms: Option<i64>,
    pub periods: usize,
    /// The length of all periods together.
    pub seconds: i64,
    /// By source and model, with every bucket 0.
    pub rows: Vec<UsageRow>,
    pub energy: Vec<EnergyView>,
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
