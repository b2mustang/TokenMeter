//! Sensor discovery and one timestamped reading of everything available.
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use tokenmeter_core::energy::{PowerSample, Quality, SensorDescriptor, SensorKind};
use tokenmeter_core::storage::scoped_identity;
use uuid::Uuid;

use crate::{nvidia, sysfs};

/// What a sensor covers, as its interface documents it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Component {
    /// The entire graphics board, from the NVIDIA driver.
    NvidiaBoard,
    /// The AMD GPU chip. On an APU this includes the CPU.
    AmdGpuSoc,
    /// One CPU package, from the Linux powercap counter.
    CpuPackage,
}

impl Component {
    pub const fn key(self) -> &'static str {
        match self {
            Self::NvidiaBoard => "nvidia_board",
            Self::AmdGpuSoc => "amd_gpu_soc",
            Self::CpuPackage => "cpu_package",
        }
    }

    pub const fn kind(self) -> SensorKind {
        match self {
            Self::NvidiaBoard | Self::AmdGpuSoc => SensorKind::Gpu,
            Self::CpuPackage => SensorKind::Cpu,
        }
    }

    /// Components in one group can overlap, so their energy must not be added.
    const fn group(self) -> &'static str {
        match self {
            Self::NvidiaBoard => "nvidia",
            Self::AmdGpuSoc | Self::CpuPackage => "processor",
        }
    }
}

/// One device value before it has an identity or a time.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Raw {
    pub component: Component,
    /// Hardware identifier. Only a keyed digest of it leaves this module.
    pub device: String,
    pub power_mw: Option<i64>,
    pub counter_uwh: Option<i64>,
    pub modulus_uwh: Option<i64>,
    pub quality: Quality,
}

#[derive(Clone, Debug)]
pub struct Reading {
    pub component: Component,
    pub sensor: SensorDescriptor,
    pub scope: Uuid,
    pub sample: PowerSample,
}

/// All sensors at one moment. Empty when this computer offers none.
pub type SensorSet = Vec<Reading>;

/// Pairs UTC with monotonic time. A sleep or a clock change starts a new epoch,
/// so no energy is ever interpolated across it.
#[derive(Debug)]
pub struct Clock {
    epoch: Uuid,
    last: Option<(i64, i64)>,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            epoch: Uuid::new_v4(),
            last: None,
        }
    }
}

impl Clock {
    const TOLERANCE_NS: i64 = 2_000_000_000;

    pub fn observe(&mut self, utc_ms: i64, monotonic_ns: i64) -> Uuid {
        if let Some((utc, monotonic)) = self.last {
            let wall = utc_ms.saturating_sub(utc).saturating_mul(1_000_000);
            let elapsed = monotonic_ns.saturating_sub(monotonic);
            if elapsed < 0 || wall.saturating_sub(elapsed).saturating_abs() > Self::TOLERANCE_NS {
                self.epoch = Uuid::new_v4();
            }
        }
        self.last = Some((utc_ms, monotonic_ns));
        self.epoch
    }
}

pub struct Telemetry {
    key: [u8; 32],
    host: Uuid,
    nvidia: Option<PathBuf>,
    sysfs: Option<PathBuf>,
    clock: Clock,
    origin: Instant,
}

impl Telemetry {
    /// Use the interfaces of this operating system. Reads nothing yet.
    pub fn new(key: [u8; 32], host: Uuid) -> Self {
        Self {
            key,
            host,
            nvidia: nvidia::executable(),
            sysfs: cfg!(target_os = "linux").then(|| PathBuf::from("/sys/class")),
            clock: Clock::default(),
            origin: Instant::now(),
        }
    }

    pub fn read(&mut self) -> SensorSet {
        let mut raw = Vec::new();
        if let Some(path) = &self.nvidia {
            raw.extend(nvidia::read(path));
        }
        if let Some(root) = &self.sysfs {
            raw.extend(sysfs::read(root));
        }
        // Stamp after reading: the values describe the moment just past.
        let utc_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_millis()).ok())
            .unwrap_or(0);
        let monotonic_ns = i64::try_from(self.origin.elapsed().as_nanos()).unwrap_or(i64::MAX);
        let epoch = self.clock.observe(utc_ms, monotonic_ns);
        raw.into_iter()
            .map(|raw| identify(&self.key, self.host, raw, epoch, utc_ms, monotonic_ns))
            .collect()
    }
}

fn identify(
    key: &[u8; 32],
    host: Uuid,
    raw: Raw,
    epoch: Uuid,
    utc_ms: i64,
    monotonic_ns: i64,
) -> Reading {
    let id = |purpose: &str, value: &str| {
        let fields: &[&[u8]] = &[
            b"telemetry-v1",
            purpose.as_bytes(),
            raw.component.key().as_bytes(),
            value.as_bytes(),
        ];
        let digest = scoped_identity(key, host, fields);
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&digest[..16]);
        Uuid::from_bytes(bytes)
    };
    let sensor = id("sensor", &raw.device);
    let group = scoped_identity(
        key,
        host,
        &[b"telemetry-group-v1", raw.component.group().as_bytes()],
    );
    let mut coverage_group = [0; 16];
    coverage_group.copy_from_slice(&group[..16]);
    Reading {
        component: raw.component,
        scope: id("scope", &raw.device),
        sensor: SensorDescriptor {
            id: sensor,
            host,
            coverage_group: Uuid::from_bytes(coverage_group),
            kind: raw.component.kind(),
            counter_modulus_uwh: raw.modulus_uwh,
        },
        sample: PowerSample {
            sensor,
            epoch,
            utc_ms,
            monotonic_ns,
            power_mw: raw.power_mw,
            counter_uwh: raw.counter_uwh,
            quality: raw.quality,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sleep_or_a_clock_change_starts_a_new_epoch() {
        let second = 1_000_000_000;
        let mut clock = Clock::default();
        let first = clock.observe(0, 0);
        assert_eq!(clock.observe(10_000, 10 * second), first);
        assert_eq!(clock.observe(21_500, 20 * second), first);
        // Suspended: wall time advanced by an hour, the monotonic clock did not.
        let second_epoch = clock.observe(3_631_500, 30 * second);
        assert_ne!(second_epoch, first);
        assert_eq!(clock.observe(3_641_500, 40 * second), second_epoch);
        // The user moved the clock back.
        assert_ne!(clock.observe(41_500, 50 * second), second_epoch);
    }

    #[test]
    fn identities_are_stable_distinct_and_never_the_hardware_identifier() {
        let raw = |component, device: &str| Raw {
            component,
            device: device.to_owned(),
            power_mw: Some(1),
            counter_uwh: None,
            modulus_uwh: None,
            quality: Quality::Valid,
        };
        let host = Uuid::from_u128(3);
        let read = |key: &[u8; 32], raw| identify(key, host, raw, Uuid::nil(), 0, 0);
        let gpu = read(&[1; 32], raw(Component::NvidiaBoard, "GPU-synthetic"));
        let same = read(&[1; 32], raw(Component::NvidiaBoard, "GPU-synthetic"));
        let other = read(&[1; 32], raw(Component::NvidiaBoard, "GPU-other"));
        let rekeyed = read(&[2; 32], raw(Component::NvidiaBoard, "GPU-synthetic"));
        assert_eq!((gpu.sensor.id, gpu.scope), (same.sensor.id, same.scope));
        assert_ne!(gpu.sensor.id, other.sensor.id);
        assert_ne!(gpu.scope, other.scope);
        assert_ne!(gpu.sensor.id, rekeyed.sensor.id);
        assert!(!format!("{gpu:?}").contains("synthetic"));
        let cpu = read(&[1; 32], raw(Component::CpuPackage, "0"));
        let apu = read(&[1; 32], raw(Component::AmdGpuSoc, "0"));
        assert_eq!(cpu.sensor.coverage_group, apu.sensor.coverage_group);
        assert_ne!(cpu.sensor.coverage_group, gpu.sensor.coverage_group);
    }
}
