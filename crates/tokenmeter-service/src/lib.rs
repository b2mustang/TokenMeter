//! The headless application service behind the desktop: opt-in choices, a
//! background collector and sanitized views. It writes nothing until the user
//! chooses something that has to be kept. The only path that a caller supplies is
//! the shared folder for company reports.
mod allowance;
mod export;
mod logs;
mod profile;
mod secrets;
mod service;
mod view;

pub use allowance::AllowanceWindow;
pub use export::ExportFormat;
pub use profile::{EnergyAssumption, Preferences, SourceName, Subscription};
pub use secrets::{OsSecrets, SecretStore, SecretUnavailable};
pub use service::{Config, Service, ServiceError};
pub use tokenmeter_codex::limits::CodexSearch;
pub use view::{
    CompanyRow, CompanyView, CostView, EnergyView, GatewayView, LimitView, Overview, PersonView,
    QuickView, QuotaSetup, RateInput, RateSeriesName, RateView, ReportingView, RunningTask,
    SensorView, SourceState, SourceView, TaskView, TaxName, TotalView, UsageRow, UsageView,
};
