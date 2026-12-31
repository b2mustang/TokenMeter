//! The headless application service behind the desktop: opt-in choices, a
//! background collector and sanitized views. It writes nothing until the user
//! turns on a first source, enters a rate or starts a task, and its callers cannot supply file
//! paths.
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
    CostView, EnergyView, GatewayView, LimitView, Overview, QuickView, QuotaSetup, RateInput,
    RateSeriesName, RateView, RunningTask, SensorView, SourceState, SourceView, TaskView, TaxName,
    TotalView, UsageRow, UsageView,
};
