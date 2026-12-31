//! Linux kernel interfaces: the powercap energy counter of each CPU package and
//! the amdgpu power sensor.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use tokenmeter_core::energy::Quality;

use crate::sensors::{Component, Raw};

const UJ_PER_UWH: i64 = 3_600;

pub(crate) fn read(class: &Path) -> Vec<Raw> {
    let mut found = Vec::new();
    for zone in entries(&class.join("powercap"), "intel-rapl:") {
        found.extend(package(&zone));
    }
    for device in entries(&class.join("hwmon"), "hwmon") {
        found.extend(amdgpu(&device));
    }
    found
}

/// Children named `<prefix><number>`. This leaves out nested zones, whose energy
/// overlaps with that of their package.
fn entries(directory: &Path, prefix: &str) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.strip_prefix(prefix)
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
        })
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths
}

fn number(path: &Path) -> io::Result<i64> {
    let text = fs::read_to_string(path)?;
    match text.trim().parse() {
        Ok(value) if value >= 0 => Ok(value),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

fn quality(error: &io::Error) -> Quality {
    match error.kind() {
        io::ErrorKind::PermissionDenied => Quality::PermissionDenied,
        _ => Quality::Unsupported,
    }
}

fn package(zone: &Path) -> Option<Raw> {
    // Other top-level zones, such as psys, overlap with the packages.
    let name = fs::read_to_string(zone.join("name")).ok()?;
    let name = name.trim();
    if !name.starts_with("package-") {
        return None;
    }
    let modulus = number(&zone.join("max_energy_range_uj"))
        .ok()
        .map(|range| range / UJ_PER_UWH)
        .filter(|&range| range > 0);
    let counter = number(&zone.join("energy_uj")).map(|energy| energy / UJ_PER_UWH);
    let (counter_uwh, quality) = match counter {
        // The range rounds down, so its last fraction would be out of bounds.
        Ok(value) if modulus.is_none_or(|m| value < m) => (Some(value), Quality::Valid),
        Ok(_) => (None, Quality::Gap),
        Err(error) => (None, quality(&error)),
    };
    Some(Raw {
        component: Component::CpuPackage,
        device: name.to_owned(),
        power_mw: None,
        counter_uwh,
        modulus_uwh: modulus,
        quality,
    })
}

fn amdgpu(device: &Path) -> Option<Raw> {
    if fs::read_to_string(device.join("name")).ok()?.trim() != "amdgpu" {
        return None;
    }
    let power = number(&device.join("power1_average"))
        .or_else(|_| number(&device.join("power1_input")))
        .map(|microwatts| microwatts / 1000);
    // hwmon numbers can change between starts. The device path does not.
    let identity = fs::canonicalize(device.join("device")).unwrap_or_else(|_| device.to_owned());
    let (power_mw, quality) = match power {
        Ok(value) => (Some(value), Quality::Valid),
        Err(error) => (None, quality(&error)),
    };
    Some(Raw {
        component: Component::AmdGpuSoc,
        device: identity.to_string_lossy().into_owned(),
        power_mw,
        counter_uwh: None,
        modulus_uwh: None,
        quality,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    /// Colons are not valid in Windows file names, so the zone prefix varies.
    fn tree(files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("tm-sysfs-{}", Uuid::new_v4()));
        for (path, content) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        root
    }

    #[test]
    fn package_counters_convert_and_other_zones_are_left_out() {
        let root = tree(&[
            ("a/name", "package-0\n"),
            ("a/energy_uj", "7200000\n"),
            ("a/max_energy_range_uj", "262143328850\n"),
            ("b/name", "psys\n"),
            ("b/energy_uj", "1\n"),
            ("c/name", "package-1\n"),
            ("c/max_energy_range_uj", "7200000\n"),
            ("d/name", "package-2\n"),
            ("d/energy_uj", "7200000\n"),
            ("d/max_energy_range_uj", "7200000\n"),
            ("e/name", "package-3\n"),
            ("e/energy_uj", "-1\n"),
        ]);
        let zone = |name: &str| package(&root.join(name));
        let first = zone("a").unwrap();
        assert_eq!(first.counter_uwh, Some(2000));
        assert_eq!(first.modulus_uwh, Some(72_817_591));
        assert_eq!((first.power_mw, first.quality), (None, Quality::Valid));
        assert_eq!(zone("b"), None);
        assert_eq!(zone("c").unwrap().quality, Quality::Unsupported);
        assert_eq!(zone("d").unwrap().quality, Quality::Gap);
        assert_eq!(zone("e").unwrap().counter_uwh, None);
        fs::remove_dir_all(root).unwrap();
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert_eq!(quality(&denied), Quality::PermissionDenied);
    }

    #[test]
    fn only_amdgpu_power_is_used() {
        let root = tree(&[
            ("hwmon/hwmon0/name", "nvme\n"),
            ("hwmon/hwmon0/power1_average", "9000000\n"),
            ("hwmon/hwmon1/name", "amdgpu\n"),
            ("hwmon/hwmon1/power1_average", "35500000\n"),
            ("hwmon/hwmon2/name", "amdgpu\n"),
            ("hwmon/hwmon2/power1_input", "7000000\n"),
            ("hwmon/other/name", "amdgpu\n"),
        ]);
        let found = read(&root);
        let powers: Vec<_> = found.iter().map(|r| r.power_mw).collect();
        assert_eq!(powers, [Some(35_500), Some(7_000)]);
        assert!(found.iter().all(|r| r.component == Component::AmdGpuSoc));
        assert_ne!(found[0].device, found[1].device);
        fs::remove_dir_all(root).unwrap();
        assert!(read(Path::new("/nonexistent/synthetic")).is_empty());
    }

    #[test]
    fn nested_zones_are_not_packages() {
        let root = tree(&[("zone-0/x", ""), ("zone-12/x", ""), ("zone-0-1/x", "")]);
        let names: Vec<_> = entries(&root, "zone-")
            .iter()
            .map(|p| p.file_name().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["zone-0", "zone-12"]);
        fs::remove_dir_all(root).unwrap();
    }
}
