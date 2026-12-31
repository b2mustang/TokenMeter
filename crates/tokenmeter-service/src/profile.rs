//! The user's choices, in one private file next to the database. It names the
//! installation's secret but never contains it.
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokenmeter_core::storage::{Coverage, Provider, ScopeKind, SourceKind, SourceRegistration};
use uuid::Uuid;

use crate::secrets::SecretStore;
use crate::service::ServiceError;

const PROFILE_FILE: &str = "profile.json";
const DATABASE_FILE: &str = "tokenmeter.sqlite";
const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceName {
    ClaudeHistory,
    ClaudeQuota,
    CodexHistory,
    CodexQuota,
    Ollama,
    LmStudio,
    Telemetry,
}

impl SourceName {
    pub const ALL: [Self; 7] = [
        Self::ClaudeHistory,
        Self::ClaudeQuota,
        Self::CodexHistory,
        Self::CodexQuota,
        Self::Ollama,
        Self::LmStudio,
        Self::Telemetry,
    ];
    /// Sources whose events count as token usage.
    pub(crate) const USAGE: [Self; 4] = [
        Self::ClaudeHistory,
        Self::CodexHistory,
        Self::Ollama,
        Self::LmStudio,
    ];

    pub(crate) fn provider(self) -> Provider {
        match self {
            Self::ClaudeHistory | Self::ClaudeQuota => Provider::ClaudeCode,
            Self::CodexHistory | Self::CodexQuota => Provider::Codex,
            // The schema files local sensors under a local runtime scope.
            Self::Ollama | Self::Telemetry => Provider::Ollama,
            Self::LmStudio => Provider::LmStudio,
        }
    }

    /// The Claude quota mailbox keeps its own private database.
    pub(crate) fn in_main_store(self) -> bool {
        self != Self::ClaudeQuota
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Gaps {
    /// Lines that could not be read as a usage record of a known shape.
    pub rejected: u64,
    /// Lines over the size limit, passed over unread.
    pub oversized: u64,
    /// Files with session totals and no per-response usage.
    pub files_without_usage: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct GatewaySettings {
    pub port: u16,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SourceSettings {
    pub id: Uuid,
    pub scope: Uuid,
    pub enabled: bool,
    pub consented_at_ms: i64,
    #[serde(default)]
    pub gaps: Gaps,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway: Option<GatewaySettings>,
}

/// A plan that the user pays for, as they typed it. TokenMeter cannot see what
/// a provider charges.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Subscription {
    pub name: String,
    /// A three-letter code, such as `USD`.
    pub currency: String,
    /// A plain decimal, such as `20.00`.
    pub price_per_month: String,
}

/// Energy that the user assumes for cloud models, as they typed it. All amounts
/// are plain decimals in watt-hours per 1,000 tokens.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnergyAssumption {
    /// None applies to every cloud model without an entry of its own.
    pub model: Option<String>,
    pub output_low: String,
    pub output_high: String,
    /// For input that was not read from a cache.
    pub input_low: String,
    pub input_high: String,
    /// Where the numbers come from, in the user's words.
    pub source: String,
}

/// The user's own choices and amounts. Everything is off or empty at first.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Preferences {
    /// Keep collecting after the window is closed.
    pub run_in_background: bool,
    /// Alert when an allowance window reaches this percentage.
    pub alert_percent: Option<u8>,
    #[serde(default)]
    pub subscriptions: Vec<Subscription>,
    #[serde(default)]
    pub energy_assumptions: Vec<EnergyAssumption>,
}

/// A report server that the user connected to with a code.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReportServer {
    pub address: String,
    /// The digest of the only certificate to accept.
    pub certificate: String,
    /// Whether the server lets this person read the reports of everyone.
    pub reader: bool,
}

/// Where reports go, and where those of others are read.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ReportTarget {
    Folder(String),
    Server(ReportServer),
}

/// The report for a company's closed network.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Reporting {
    /// Random and used for nothing else, so a report cannot be linked to this
    /// installation's other numbers.
    pub id: Uuid,
    pub target: ReportTarget,
    /// Empty until the user enters one. A server knows the name already.
    pub name: String,
    pub include_tasks: bool,
    /// When reporting was on. Usage from outside is never reported.
    pub periods: Vec<(i64, Option<i64>)>,
    /// Reporting was turned off, and the last report has not arrived yet.
    pub unsent: bool,
}

impl Reporting {
    pub fn new(target: ReportTarget, name: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            target,
            name,
            include_tasks: false,
            periods: Vec::new(),
            unsent: false,
        }
    }

    /// Names the personal key for a server in the credential store.
    pub fn key_name(&self) -> String {
        format!("report-key-{}", self.id)
    }

    pub fn is_on(&self) -> bool {
        self.periods.iter().any(|(_, end)| end.is_none())
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Profile {
    version: u32,
    pub host: Uuid,
    pub paused: bool,
    pub sources: BTreeMap<SourceName, SourceSettings>,
    #[serde(default)]
    pub preferences: Preferences,
    /// Allowance windows that already alerted, and until when they stay silent.
    #[serde(default)]
    pub alerted: BTreeMap<String, i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reporting: Option<Reporting>,
}

pub(crate) fn hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_key(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut key = [0; 32];
    for (index, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(key)
}

pub(crate) fn database(directory: &Path) -> PathBuf {
    directory.join(DATABASE_FILE)
}

impl Profile {
    pub fn create() -> Self {
        Self {
            version: VERSION,
            host: Uuid::new_v4(),
            paused: false,
            sources: BTreeMap::new(),
            preferences: Preferences::default(),
            alerted: BTreeMap::new(),
            reporting: None,
        }
    }

    fn key_name(&self) -> String {
        format!("identity-key-{}", self.host)
    }

    /// Create the key of a new installation. It keys the digests of provider
    /// identifiers, and the gateway tokens are derived from it.
    pub fn create_key(&self, secrets: &dyn SecretStore) -> Result<[u8; 32], ServiceError> {
        let mut key = [0; 32];
        getrandom::fill(&mut key).map_err(|_| ServiceError::Random)?;
        secrets.write(&self.key_name(), &hex(&key))?;
        // Use it only once the store has proved that it keeps it.
        match self.read_key(secrets)? {
            stored if stored == key => Ok(key),
            _ => Err(ServiceError::SecretStore),
        }
    }

    /// A lost key is never replaced. New records would look unrelated to the old
    /// ones and be counted twice.
    pub fn read_key(&self, secrets: &dyn SecretStore) -> Result<[u8; 32], ServiceError> {
        secrets
            .read(&self.key_name())?
            .as_deref()
            .and_then(parse_key)
            .ok_or(ServiceError::SecretStore)
    }

    /// None before the first opt-in. A database without its profile, or the
    /// reverse, cannot be continued safely and is reported instead.
    pub fn load(directory: &Path) -> Result<Option<Self>, ServiceError> {
        let text = match fs::read_to_string(directory.join(PROFILE_FILE)) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return if database(directory).exists() {
                    Err(ServiceError::Profile)
                } else {
                    Ok(None)
                };
            }
            Err(_) => return Err(ServiceError::Profile),
        };
        let profile: Self = serde_json::from_str(&text).map_err(|_| ServiceError::Profile)?;
        // The profile is written first, so one without sources may have no database.
        if profile.version != VERSION
            || (!profile.sources.is_empty() && !database(directory).exists())
        {
            return Err(ServiceError::Profile);
        }
        Ok(Some(profile))
    }

    /// Replace the file as a whole, so a crash leaves the old or the new one.
    pub fn save(&self, directory: &Path) -> Result<(), ServiceError> {
        let write = || -> io::Result<()> {
            let temporary = directory.join("profile.json.new");
            let mut file = private_file(&temporary)?;
            file.write_all(&serde_json::to_vec_pretty(self)?)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temporary, directory.join(PROFILE_FILE))
        };
        write().map_err(|_| ServiceError::Storage)
    }

    pub fn registration(&self, name: SourceName) -> Option<SourceRegistration> {
        let settings = self.sources.get(&name)?;
        let provider = name.provider();
        Some(SourceRegistration {
            id: settings.id,
            scope: settings.scope,
            host: self.host,
            provider,
            scope_kind: match provider {
                Provider::Ollama | Provider::LmStudio => ScopeKind::LocalRuntime,
                Provider::ClaudeCode | Provider::Codex => ScopeKind::UnknownIsolated,
            },
            kind: match name {
                SourceName::ClaudeHistory | SourceName::CodexHistory => SourceKind::Log,
                SourceName::ClaudeQuota => SourceKind::Statusline,
                SourceName::Ollama | SourceName::LmStudio => SourceKind::Gateway,
                SourceName::Telemetry | SourceName::CodexQuota => SourceKind::SupportedApi,
            },
            coverage: match name {
                SourceName::ClaudeQuota | SourceName::CodexQuota => Coverage::Quota,
                SourceName::Telemetry => Coverage::Telemetry,
                _ => Coverage::RequestEvents,
            },
            consented_at_ms: settings.consented_at_ms,
            adapter_version: 1,
        })
    }
}

/// On Windows the per-user application folder already limits access.
pub(crate) fn private_directory(directory: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(directory)
}

/// Held for as long as this process collects. Two collectors would record the
/// same energy twice and overwrite each other's choices.
pub(crate) fn lock_directory(directory: &Path) -> Result<File, ServiceError> {
    let file = private_file(&directory.join("lock")).map_err(|_| ServiceError::Storage)?;
    // `is_locked` in another process can hold it for a moment.
    for _ in 0..3 {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
            Err(fs::TryLockError::Error(_)) => return Err(ServiceError::Storage),
        }
    }
    Err(ServiceError::InUse)
}

/// Whether another process collects into this folder. Creates nothing.
pub(crate) fn is_locked(directory: &Path) -> bool {
    File::open(directory.join("lock"))
        .is_ok_and(|file| matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock)))
}

pub(crate) fn private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}
