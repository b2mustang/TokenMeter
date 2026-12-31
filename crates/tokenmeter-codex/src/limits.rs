//! Current limits from the user's own installed Codex, through its documented App
//! Server. Codex uses its own sign-in, which this module never sees. The only
//! account request is `account/rateLimits/read`, which changes nothing.
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::value::RawValue;

const MAX_REPLY_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LIMITS: usize = 32;
const EXIT_WAIT: Duration = Duration::from_secs(3);
/// JSON-RPC "invalid request". Codex answers with it when it is signed out, uses
/// an API key, or is too old to know the request.
const REFUSED: i64 = -32600;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LimitsError {
    /// Codex answered that it cannot report limits for this sign-in.
    Unsupported,
    /// Codex did not start, ended early or reported a failure.
    Failed,
    TimedOut,
    Cancelled,
    /// The reply does not have the documented form.
    Format,
}

/// One rolling window of one limit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LimitWindow {
    /// Codex's identifier of the limit, such as `codex`.
    pub limit: String,
    pub name: Option<String>,
    /// Percentage points times 10,000.
    pub used_scale4: i64,
    pub duration_mins: Option<i64>,
    pub resets_at_ms: Option<i64>,
}

/// Where the Codex program may be. Looked up again for each reading, because an
/// update can move it.
#[derive(Clone, Debug, Default)]
pub struct CodexSearch {
    /// Folders that hold the program itself, in order of preference.
    pub folders: Vec<PathBuf>,
    /// A folder with one subfolder for each installed version.
    pub versions: Option<PathBuf>,
}

impl CodexSearch {
    pub fn from_environment(home: Option<&Path>) -> Self {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut folders: Vec<PathBuf> = std::env::split_paths(&path).collect();
        if cfg!(unix) {
            // A desktop session often has a shorter PATH than a terminal.
            folders.extend(home.map(|home| home.join(".local/bin")));
            folders.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        }
        Self {
            folders,
            versions: std::env::var_os("LOCALAPPDATA")
                .filter(|_| cfg!(windows))
                .map(|local| Path::new(&local).join("OpenAI/Codex/bin")),
        }
    }

    pub fn find(&self) -> Option<PathBuf> {
        let names: &[&str] = if cfg!(windows) {
            &["codex.exe", "codex.cmd"]
        } else {
            &["codex"]
        };
        let within = |folder: &Path| {
            // A relative entry would depend on the current folder.
            let mut paths = names.iter().map(|name| folder.join(name));
            paths.find(|path| path.is_absolute() && path.is_file())
        };
        self.folders.iter().find_map(|f| within(f)).or_else(|| {
            std::fs::read_dir(self.versions.as_ref()?)
                .ok()?
                .filter_map(|entry| within(&entry.ok()?.path()))
                .max_by_key(|path| path.metadata().and_then(|m| m.modified()).ok())
        })
    }
}

/// The command that serves one client over its standard input and output.
pub fn app_server(program: &Path, folder: &Path) -> Command {
    let mut command = Command::new(program);
    command.arg(OsStr::new("app-server")).current_dir(folder);
    command
}

#[derive(Deserialize)]
struct Message<'a> {
    id: Option<i64>,
    /// Only notifications and requests of the server have one.
    method: Option<String>,
    #[serde(borrow)]
    result: Option<&'a RawValue>,
    error: Option<Failure>,
}
/// The message text could name an account, so it is not read.
#[derive(Deserialize)]
struct Failure {
    code: i64,
}

// Account, plan and credit fields are left out on purpose.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reply {
    rate_limits: Snapshot,
    rate_limits_by_limit_id: Option<BTreeMap<String, Snapshot>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    limit_id: Option<String>,
    limit_name: Option<String>,
    primary: Option<Window>,
    secondary: Option<Window>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    used_percent: f64,
    window_duration_mins: Option<i64>,
    /// Unix seconds.
    resets_at: Option<i64>,
}

fn label(text: String) -> Option<String> {
    let valid = !text.is_empty() && text.len() <= 64 && !text.chars().any(char::is_control);
    valid.then_some(text)
}

/// Read a reply to `account/rateLimits/read`. One bad value rejects all of it.
pub fn parse(reply: &str) -> Result<Vec<LimitWindow>, LimitsError> {
    let reply: Reply = serde_json::from_str(reply).map_err(|_| LimitsError::Format)?;
    let limits: Vec<_> = match reply.rate_limits_by_limit_id {
        Some(limits) if !limits.is_empty() => limits
            .into_iter()
            .map(|(id, snapshot)| (Some(id), snapshot))
            .collect(),
        // Older versions report a single limit.
        _ => vec![(reply.rate_limits.limit_id.clone(), reply.rate_limits)],
    };
    let mut windows = Vec::new();
    for (id, snapshot) in limits {
        let limit = label(id.unwrap_or_else(|| "codex".into())).ok_or(LimitsError::Format)?;
        let name = snapshot.limit_name.and_then(label);
        for window in [snapshot.primary, snapshot.secondary].into_iter().flatten() {
            let used = window.used_percent;
            let valid = (0.0..=10_000.0).contains(&used)
                && window.window_duration_mins.is_none_or(|m| m > 0)
                && window
                    .resets_at
                    .is_none_or(|s| (0..=100_000_000_000).contains(&s));
            if !valid || windows.len() == MAX_LIMITS {
                return Err(LimitsError::Format);
            }
            windows.push(LimitWindow {
                limit: limit.clone(),
                name: name.clone(),
                used_scale4: (used * 10_000.0).round() as i64,
                duration_mins: window.window_duration_mins,
                resets_at_ms: window.resets_at.map(|s| s * 1000),
            });
        }
    }
    Ok(windows)
}

/// Start the server, ask once and end it again. This can take seconds, so call it
/// on its own thread. Setting `cancel` ends it early.
pub fn read(
    mut command: Command,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<Vec<LimitWindow>, LimitsError> {
    let deadline = Instant::now() + timeout;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // It can hold personal details, so it is not even read.
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command.spawn().map_err(|_| LimitsError::Failed)?;
    let answer = ask(&mut child, deadline, cancel);
    // The server ends when its input closes, which `ask` has just done.
    end(&mut child);
    parse(&answer?)
}

fn ask(child: &mut Child, deadline: Instant, cancel: &AtomicBool) -> Result<String, LimitsError> {
    let mut input = child.stdin.take().ok_or(LimitsError::Failed)?;
    let output = child.stdout.take().ok_or(LimitsError::Failed)?;
    let (sender, lines) = channel();
    // It ends with the server's output, or with this receiver.
    std::thread::spawn(move || {
        let mut output = BufReader::new(output.take(MAX_REPLY_BYTES));
        let mut line = Vec::new();
        while output.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            if sender.send(std::mem::take(&mut line)).is_err() {
                break;
            }
        }
    });
    let mut send = |message: &str| {
        writeln!(input, "{message}")
            .and_then(|()| input.flush())
            .map_err(|_| LimitsError::Failed)
    };
    send(&format!(
        r#"{{"method":"initialize","id":0,"params":{{"clientInfo":{{"name":"tokenmeter","title":"TokenMeter","version":"{}"}}}}}}"#,
        env!("CARGO_PKG_VERSION")
    ))?;
    reply(&lines, 0, deadline, cancel)?;
    send(r#"{"method":"initialized"}"#)?;
    send(r#"{"method":"account/rateLimits/read","id":1}"#)?;
    reply(&lines, 1, deadline, cancel)
}

fn reply(
    lines: &Receiver<Vec<u8>>,
    id: i64,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<String, LimitsError> {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(LimitsError::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(LimitsError::TimedOut);
        }
        let line = match lines.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err(LimitsError::Failed),
        };
        // Pass over notifications, server requests and lines of another kind.
        let Ok(message) = serde_json::from_slice::<Message>(&line) else {
            continue;
        };
        if message.id != Some(id) || message.method.is_some() {
            continue;
        }
        return match (message.result, message.error) {
            (Some(result), None) => Ok(result.get().to_owned()),
            (_, Some(Failure { code: REFUSED })) => Err(LimitsError::Unsupported),
            _ => Err(LimitsError::Failed),
        };
    }
}

/// Wait for the server to end by itself. Otherwise end it together with the
/// programs it started, because `codex` can be a script around the real one.
fn end(child: &mut Child) {
    let deadline = Instant::now() + EXIT_WAIT;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => break,
        }
    }
    let id = child.id();
    let mut stop = if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let mut stop = Command::new(Path::new(&root).join(r"System32\taskkill.exe"));
        stop.args(["/T", "/F", "/PID", &id.to_string()]);
        stop
    } else {
        // The server leads its own process group.
        let mut stop = Command::new("/bin/kill");
        stop.args(["-KILL", "--", &format!("-{id}")]);
        stop
    };
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut stop, 0x0800_0000);
    let _ = stop
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
    let _ = child.wait();
}
