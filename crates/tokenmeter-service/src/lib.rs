//! The headless application service behind the desktop: opt-in choices, a
//! background collector and sanitized views. It writes nothing until the user
//! turns on a first source or enters a rate, and its callers cannot supply file
//! paths.
mod export;
mod logs;
mod profile;
mod secrets;
mod service;
mod view;

pub use export::ExportFormat;
pub use profile::SourceName;
pub use secrets::{OsSecrets, SecretStore, SecretUnavailable};
pub use service::{Config, Service, ServiceError};
pub use tokenmeter_codex::limits::CodexSearch;
pub use view::{
    CostView, EnergyView, GatewayView, LimitView, Overview, QuotaSetup, RateInput, RateSeriesName,
    RateView, SensorView, SourceState, SourceView, TaxName, TotalView, UsageRow, UsageView,
};
