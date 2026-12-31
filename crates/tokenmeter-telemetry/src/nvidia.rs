//! Board power from the `nvidia-smi` tool that ships with the NVIDIA driver.
//! NVIDIA does not promise a stable output format, so anything unexpected is
//! treated as unsupported.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tokenmeter_core::energy::Quality;

use crate::sensors::{Component, Raw};

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_OUTPUT: u64 = 64 << 10;
/// The documented exit code for a device this user may not access.
const NO_PERMISSION: i32 = 4;

/// The driver's own fixed location. The search path is never consulted, so
/// another program of the same name cannot be started by mistake.
pub(crate) fn executable() -> Option<PathBuf> {
    let path = if cfg!(windows) {
        PathBuf::from(std::env::var_os("SystemRoot")?).join(r"System32\nvidia-smi.exe")
    } else if cfg!(target_os = "linux") {
        PathBuf::from("/usr/bin/nvidia-smi")
    } else {
        return None;
    };
    (path.is_absolute() && path.is_file()).then_some(path)
}

pub(crate) fn read(executable: &Path) -> Vec<Raw> {
    match run(executable) {
        Some((Some(0), output)) => parse(&output),
        Some((Some(NO_PERMISSION), _)) => {
            vec![raw("denied", None, Quality::PermissionDenied)]
        }
        _ => Vec::new(),
    }
}

/// Run one bounded query. None if it could not start or did not end in time.
fn run(executable: &Path) -> Option<(Option<i32>, String)> {
    let mut command = Command::new(executable);
    command
        .args([
            "--query-gpu=uuid,power.draw",
            "--format=csv,noheader,nounits",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut output = String::new();
        let read = stdout.take(MAX_OUTPUT).read_to_string(&mut output);
        read.is_ok().then_some(output)
    });
    let code = wait(&mut child)?;
    Some((code, reader.join().ok()??))
}

fn wait(child: &mut Child) -> Option<Option<i32>> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.code()),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn raw(device: &str, power_mw: Option<i64>, quality: Quality) -> Raw {
    Raw {
        component: Component::NvidiaBoard,
        device: device.to_owned(),
        power_mw,
        counter_uwh: None,
        modulus_uwh: None,
        quality,
    }
}

/// One line per GPU: its UUID and its power in watts. A single unexpected line
/// means the format is not the reviewed one, and nothing is used.
fn parse(output: &str) -> Vec<Raw> {
    let line = |line: &str| {
        let (uuid, power) = line.split_once(", ")?;
        let id = uuid.strip_prefix("GPU-")?;
        if id.len() != 36 || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            return None;
        }
        // Unsupported values are bracketed words, such as [N/A].
        if power.starts_with('[') && power.ends_with(']') {
            return Some(raw(uuid, None, Quality::Unsupported));
        }
        Some(raw(uuid, Some(milliwatts(power)?), Quality::Valid))
    };
    output
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(line)
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

/// Exact decimal watts to milliwatts, without a floating-point step.
fn milliwatts(watts: &str) -> Option<i64> {
    let (whole, fraction) = watts.split_once('.').unwrap_or((watts, "0"));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !digits(fraction) || whole.len() > 5 || fraction.len() > 3 {
        return None;
    }
    let whole: i64 = whole.parse().ok()?;
    let fraction: i64 = format!("{fraction:0<3}").parse().ok()?;
    Some(whole * 1000 + fraction)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "GPU-00000000-1111-2222-3333-444444444444";
    const B: &str = "GPU-aaaaaaaa-1111-2222-3333-444444444444";

    #[test]
    fn supported_and_unsupported_boards_are_read_exactly() {
        let output = format!("{A}, 20.81\r\n{B}, [N/A]\r\n");
        assert_eq!(
            parse(&output),
            [
                raw(A, Some(20_810), Quality::Valid),
                raw(B, None, Quality::Unsupported)
            ]
        );
        for (watts, expected) in [
            ("0.00", 0),
            ("350", 350_000),
            ("7.5", 7_500),
            ("1.005", 1_005),
        ] {
            assert_eq!(milliwatts(watts), Some(expected));
        }
    }

    #[test]
    fn an_unexpected_format_yields_nothing() {
        for output in [
            String::new(),
            "NVIDIA-SMI has failed because it could not communicate with the driver".into(),
            format!("{A}, 20.81 W"),
            format!("{A}, -5.00"),
            format!("{A}, 1e3"),
            format!("{A}, 20,81"),
            format!("{A}, "),
            format!("{A}, 20.81\nuuid, power.draw"),
            "MIG-00000000-1111-2222-3333-444444444444, 20.81".into(),
        ] {
            assert!(parse(&output).is_empty(), "{output}");
        }
    }

    #[test]
    fn a_missing_program_yields_nothing() {
        assert!(read(Path::new("/nonexistent/synthetic-tool")).is_empty());
    }
}
