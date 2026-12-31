//! Opt-in local power telemetry. Each sensor covers one named part of the
//! computer. None of them measures the whole system or wall power.
mod meter;
mod nvidia;
mod sensors;
mod sysfs;

pub use meter::{ADAPTER_VERSION, Meter};
pub use sensors::{Clock, Component, Reading, SensorSet, Telemetry};
