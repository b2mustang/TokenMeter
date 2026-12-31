//! One worker thread collects from the sources the user turned on. Commands from
//! the window share its state and wake it.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs::File;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tokenmeter_claude::collector;
use tokenmeter_codex::limits::{self, CodexSearch, LimitWindow, LimitsError};
use tokenmeter_core::energy::{
    CloudAssumption, Currency, ElectricityRate, EnergyGroup, RateRepository, RateSeries,
    RateSource, TaxTreatment,
};
use tokenmeter_core::pricing::PRICES_CHECKED_ON;
use tokenmeter_core::storage::{Store, StoreError, scoped_identity};
use tokenmeter_core::usage::RegistryLabel;
use tokenmeter_core::usage_store::{ModelSelection, TimeSelection, UsageQuery};
use tokenmeter_gateway::{AccessToken, Gateway, GatewayConfig, ObservedRequest, store_requests};
use tokenmeter_report::is_label;
use tokenmeter_telemetry::{Meter, Reading, Telemetry};
use tokio::sync::mpsc as queue;
use uuid::Uuid;

use crate::allowance::{self, AllowanceWindow};
use crate::export::{self, ExportFormat};
use crate::logs::{LogImporter, Step};
use crate::profile::{
    EnergyAssumption, GatewaySettings, Preferences, Profile, SourceName, SourceSettings,
    Subscription, database, hex, is_locked, lock_directory, private_directory, private_file,
};
use crate::secrets::{SecretStore, SecretUnavailable};
use crate::view::{
    CostView, EnergyView, GatewayView, LimitView, Overview, QuickView, QuotaSetup, RateInput,
    RateSeriesName, RateView, RunningTask, SensorView, SourceState, SourceView, TaxName, UsageRow,
    UsageView,
};

mod reporting;
mod tasks;

/// Provisional cadences. The owner has not yet chosen product defaults.
const SCAN_EVERY: Duration = Duration::from_secs(30);
const SAMPLE_EVERY: Duration = Duration::from_secs(10);
const DRAIN_EVERY: Duration = Duration::from_secs(2);
const MAX_SAMPLE_GAP: Duration = Duration::from_secs(30);
const GATEWAY_QUEUE: usize = 1024;
/// Each reading starts Codex for a moment, so they are far apart, and further
/// apart after each failure.
const LIMITS_EVERY: Duration = Duration::from_secs(5 * 60);
const LIMITS_AT_MOST_EVERY: Duration = Duration::from_secs(60 * 60);
const LIMITS_TIMEOUT: Duration = Duration::from_secs(30);
/// The user can ask for a new reading, but not in quick succession.
const LIMITS_AGAIN_AFTER: Duration = Duration::from_secs(30);
const LIMITS_FRESH_MS: i64 = 15 * 60 * 1000;
/// Alerts that the desktop has not shown yet.
const MAX_ALERTS: usize = 16;
const MAX_SUBSCRIPTIONS: usize = 20;
const MAX_ASSUMPTIONS: usize = 50;
/// Far above any published estimate. It keeps a mistyped number from passing.
const MAX_WH_PER_THOUSAND: i64 = 1_000;
const SHOW_FILE: &str = "show-window";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ServiceError {
    /// The profile is missing, unreadable or does not match the database.
    Profile,
    /// The credential store is unavailable or no longer holds the key.
    SecretStore,
    /// Another TokenMeter is already collecting into the same folder.
    InUse,
    Storage,
    Busy,
    Random,
    InvalidInput,
    /// The service is still starting, or has stopped.
    NotRunning,
    /// A rate must start after the current one, and not in the future.
    RateOrder,
    Export,
    /// The system did not accept a notification.
    Notification,
    /// The shared folder for company reports cannot be read.
    ReportFolder,
    /// This is not a connection code for a report server.
    ReportCode,
    /// The report server does not answer.
    ReportServer,
    /// Something else answers in its place.
    ReportCertificate,
    /// The report server does not accept the personal key.
    ReportKey,
    /// The report server gave an answer that does not help.
    ReportAnswer,
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for ServiceError {}
impl From<SecretUnavailable> for ServiceError {
    fn from(_: SecretUnavailable) -> Self {
        Self::SecretStore
    }
}
impl From<StoreError> for ServiceError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Busy => Self::Busy,
            _ => Self::Storage,
        }
    }
}

/// Every location the service may use. The window cannot change them.
#[derive(Clone, Debug)]
pub struct Config {
    pub data_dir: PathBuf,
    pub claude_home: Option<PathBuf>,
    pub codex_home: Option<PathBuf>,
    /// The loopback ports of the local runtimes, normally 11434 and 1234.
    pub ollama_port: u16,
    pub lm_studio_port: u16,
    /// The installed `tokenmeter-claude` status line helper.
    pub quota_helper: Option<PathBuf>,
    /// Where to look for the user's installed Codex.
    pub codex: CodexSearch,
    pub export_dir: Option<PathBuf>,
}

struct RunningGateway {
    gateway: Gateway,
    observed: queue::Receiver<ObservedRequest>,
    /// Observations read from the queue that are not stored yet.
    unsaved: Vec<ObservedRequest>,
}

struct State {
    profile: Option<Profile>,
    /// None also when the credential store failed. Nothing is collected then.
    key: Option<[u8; 32]>,
    lock: Option<File>,
    problem: Option<ServiceError>,
    store: Option<Store>,
    logs: BTreeMap<SourceName, LogImporter>,
    gateways: BTreeMap<SourceName, RunningGateway>,
    meter: Option<Meter>,
    sensors: Option<Vec<SensorView>>,
    quota: Option<collector::Reading>,
    /// What Codex reported, and when. Kept in memory only.
    limits: Option<(i64, Vec<LimitWindow>)>,
    /// Why the last reading failed. None in it means that Codex was not found.
    limits_failure: Option<Option<LimitsError>>,
    last_success: BTreeMap<SourceName, i64>,
    failing: BTreeSet<SourceName>,
    alerts: Vec<AllowanceWindow>,
    report: reporting::Progress,
    unsaved_changes: bool,
}

enum Signal {
    /// Apply the settings and look for new data now.
    Refresh,
    Stop,
}

impl Config {
    fn runtime_port(&self, name: SourceName) -> Option<u16> {
        match name {
            SourceName::Ollama => Some(self.ollama_port),
            SourceName::LmStudio => Some(self.lm_studio_port),
            _ => None,
        }
    }
}

pub struct Service {
    config: Config,
    secrets: Arc<dyn SecretStore>,
    state: Arc<Shared>,
    signal: Sender<Signal>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// The state that the collector and the window share.
struct Shared {
    state: Mutex<State>,
    /// Calls that are waiting for the state.
    waiting: AtomicUsize,
}

/// A panic in one step must not take the whole application down with it.
fn lock(shared: &Shared) -> MutexGuard<'_, State> {
    shared.waiting.fetch_add(1, Ordering::SeqCst);
    let state = shared.state.lock();
    shared.waiting.fetch_sub(1, Ordering::SeqCst);
    state.unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Shared {
    /// Let waiting calls go first. A mutex is not a queue: without this, the
    /// collector can take it again and again while the window waits.
    fn give_way(&self) {
        while self.waiting.load(Ordering::SeqCst) > 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl State {
    fn load(config: &Config, secrets: &dyn SecretStore) -> Self {
        let mut state = Self {
            profile: None,
            key: None,
            lock: None,
            problem: None,
            store: None,
            logs: [SourceName::ClaudeHistory, SourceName::CodexHistory]
                .map(|name| (name, LogImporter::new(name)))
                .into(),
            gateways: BTreeMap::new(),
            meter: None,
            sensors: None,
            quota: None,
            limits: None,
            limits_failure: None,
            last_success: BTreeMap::new(),
            failing: BTreeSet::new(),
            alerts: Vec::new(),
            report: reporting::Progress::default(),
            unsaved_changes: false,
        };
        state.problem = state.open(&config.data_dir, secrets).err();
        state
    }

    fn open(&mut self, directory: &Path, secrets: &dyn SecretStore) -> Result<(), ServiceError> {
        let Some(profile) = Profile::load(directory)? else {
            return Ok(());
        };
        self.lock = Some(lock_directory(directory)?);
        self.store = Some(Store::open(&database(directory))?);
        // From here on the history is readable, even without the key.
        let key = profile.read_key(secrets);
        self.profile = Some(profile);
        self.key = Some(key?);
        Ok(())
    }

    /// Try the credential store again, for example after the user unlocked it.
    fn retry_key(&mut self, secrets: &dyn SecretStore) {
        if self.problem == Some(ServiceError::SecretStore)
            && let Some(profile) = &self.profile
            && let Ok(key) = profile.read_key(secrets)
        {
            self.key = Some(key);
            self.problem = None;
        }
    }

    fn enabled(&self, name: SourceName) -> bool {
        self.profile
            .as_ref()
            .and_then(|p| p.sources.get(&name))
            .is_some_and(|s| s.enabled)
    }

    /// Stored history needs no key. No data and unreadable data must stay apart.
    fn readable(&self) -> Result<(), ServiceError> {
        match self.problem {
            Some(problem) if self.store.is_none() => Err(problem),
            _ => Ok(()),
        }
    }

    /// Whether data of this source may be recorded right now.
    fn collecting(&self, name: SourceName) -> bool {
        self.enabled(name) && !self.paused() && self.key.is_some()
    }

    fn paused(&self) -> bool {
        self.profile.as_ref().is_some_and(|p| p.paused)
    }

    /// Create the private folder, key, profile and database on the first use.
    fn prepare(
        &mut self,
        directory: &Path,
        secrets: &dyn SecretStore,
    ) -> Result<(&mut Profile, &mut Store), ServiceError> {
        if let Some(problem) = self.problem {
            return Err(problem);
        }
        if self.profile.is_none() {
            let profile = Profile::create();
            // First, so that nothing is written where no key can be kept.
            let key = profile.create_key(secrets)?;
            private_directory(directory).map_err(|_| ServiceError::Storage)?;
            let lock = lock_directory(directory)?;
            profile.save(directory)?;
            self.key = Some(key);
            self.lock = Some(lock);
            self.profile = Some(profile);
        }
        if self.store.is_none() {
            self.store = Some(Store::open(&database(directory))?);
        }
        match (&mut self.profile, &mut self.store) {
            (Some(profile), Some(store)) => Ok((profile, store)),
            _ => Err(ServiceError::Storage),
        }
    }

    /// Record the result of one collection attempt.
    fn outcome(&mut self, name: SourceName, succeeded: bool) {
        if succeeded {
            self.failing.remove(&name);
            self.last_success.insert(name, now_ms());
        } else {
            self.failing.insert(name);
        }
    }

    /// Store what the gateways observed. While paused, or after consent ends,
    /// requests still pass through and their observations are discarded.
    fn drain(&mut self) {
        let names: Vec<_> = self.gateways.keys().copied().collect();
        for name in names {
            let keep = self.collecting(name);
            let source = self.profile.as_ref().and_then(|p| p.registration(name));
            let (Some(running), Some(store), Some(source), Some(key)) = (
                self.gateways.get_mut(&name),
                self.store.as_mut(),
                source,
                self.key,
            ) else {
                continue;
            };
            while running.unsaved.len() < GATEWAY_QUEUE {
                let Ok(request) = running.observed.try_recv() else {
                    break;
                };
                running.unsaved.push(request);
            }
            if !keep {
                running.unsaved.clear();
            }
            if running.unsaved.is_empty() {
                continue;
            }
            let stored = store_requests(store, &source, &key, now_ms(), &running.unsaved);
            if stored.is_ok() {
                running.unsaved.clear();
            }
            self.outcome(name, stored.is_ok());
        }
    }

    fn import(&mut self) -> bool {
        let now = now_ms();
        for name in [SourceName::CodexHistory, SourceName::ClaudeHistory] {
            if !self.collecting(name) {
                continue;
            }
            let (Some(profile), Some(store), Some(importer), Some(key)) = (
                self.profile.as_mut(),
                self.store.as_mut(),
                self.logs.get_mut(&name),
                self.key,
            ) else {
                continue;
            };
            let Some(source) = profile.registration(name) else {
                continue;
            };
            match importer.step(store, &source, &key, now) {
                Ok(Step::Idle) => {}
                Ok(Step::Imported(found)) => {
                    if let Some(settings) = profile.sources.get_mut(&name) {
                        let gaps = &mut settings.gaps;
                        let old = gaps.clone();
                        gaps.rejected += found.rejected;
                        gaps.oversized += found.oversized;
                        gaps.files_without_usage += found.files_without_usage;
                        self.unsaved_changes |= *gaps != old;
                    }
                    self.outcome(name, true);
                    return true;
                }
                Err(_) => {
                    self.outcome(name, false);
                    return false;
                }
            }
        }
        false
    }

    /// What the tools reported last, in one form. Empty for sources that are off.
    fn allowances(&self, now: i64) -> Vec<AllowanceWindow> {
        let mut windows = Vec::new();
        if let Some(reading) = &self.quota
            && self.enabled(SourceName::ClaudeQuota)
        {
            for (window, minutes) in [(&reading.five_hour, 300), (&reading.seven_day, 10_080)] {
                if let Some(window) = window
                    && let Some(used_scale4) = window.used_scale4
                {
                    windows.push(AllowanceWindow {
                        source: SourceName::ClaudeQuota,
                        limit: "claude".into(),
                        name: None,
                        window_minutes: Some(minutes),
                        used_scale4,
                        reset_at_ms: window.reset_at_ms,
                        stale: window.stale || window.reset_at_ms.is_some_and(|r| now >= r),
                    });
                }
            }
        }
        if let Some((received, limits)) = &self.limits
            && self.enabled(SourceName::CodexQuota)
        {
            let views = limit_views(*received, limits, now).into_iter();
            windows.extend(views.map(|view| {
                AllowanceWindow {
                    source: SourceName::CodexQuota,
                    name: view
                        .name
                        .or((view.limit != "codex").then(|| view.limit.clone())),
                    limit: view.limit,
                    window_minutes: view.window_minutes,
                    used_scale4: view.used_scale4,
                    reset_at_ms: view.reset_at_ms,
                    stale: view.stale,
                }
            }));
        }
        windows
    }

    /// Queue an alert for each window that has just reached the user's threshold.
    fn check_alerts(&mut self, now: i64) {
        if self.paused() || self.problem.is_some() {
            return;
        }
        let windows = self.allowances(now);
        let Some(profile) = &mut self.profile else {
            return;
        };
        let Some(percent) = profile.preferences.alert_percent else {
            return;
        };
        let before = profile.alerted.clone();
        let due = allowance::due(&windows, percent, &mut profile.alerted, now);
        self.unsaved_changes |= profile.alerted != before;
        self.alerts.extend(due);
        self.alerts.truncate(MAX_ALERTS);
    }

    fn save_changes(&mut self, directory: &Path) {
        if self.unsaved_changes
            && let Some(profile) = &self.profile
            && profile.save(directory).is_ok()
        {
            self.unsaved_changes = false;
        }
    }

    fn scan(&mut self, config: &Config) {
        for (name, home) in [
            (SourceName::ClaudeHistory, &config.claude_home),
            (SourceName::CodexHistory, &config.codex_home),
        ] {
            if !self.collecting(name) {
                continue;
            }
            if let Some(importer) = self.logs.get_mut(&name) {
                match home {
                    Some(home) => importer.scan(home),
                    None => importer.folder_missing = true,
                }
                if importer.remaining() == 0 && !importer.folder_missing {
                    self.outcome(name, true);
                }
            }
        }
        if self.collecting(SourceName::ClaudeQuota)
            && let Some(id) = self.quota_source()
        {
            let reading = collector::read(&quota_directory(&config.data_dir, id), id).ok();
            self.outcome(SourceName::ClaudeQuota, reading.is_some());
            if reading.is_some() {
                self.quota = reading;
            }
        }
    }

    /// Record one answer of Codex. A failure keeps the last reading, which then
    /// ages until it counts as out of date.
    fn record_limits(&mut self, answer: Result<Vec<LimitWindow>, Option<LimitsError>>) {
        // The user may have paused or turned it off in the meantime.
        if !self.collecting(SourceName::CodexQuota) {
            return;
        }
        self.outcome(SourceName::CodexQuota, answer.is_ok());
        match answer {
            Ok(windows) => {
                self.limits = Some((now_ms(), windows));
                self.limits_failure = None;
            }
            Err(failure) => {
                // Another sign-in may be active now, so its limits are unknown.
                if failure == Some(LimitsError::Unsupported) {
                    self.limits = None;
                }
                self.limits_failure = Some(failure);
            }
        }
    }

    fn quota_source(&self) -> Option<Uuid> {
        let settings = self
            .profile
            .as_ref()?
            .sources
            .get(&SourceName::ClaudeQuota)?;
        Some(settings.id)
    }

    fn measure(&mut self, readings: &[Reading]) {
        let name = SourceName::Telemetry;
        // The user may have paused or turned it off while the sensors were read.
        if !self.collecting(name) {
            return;
        }
        self.sensors = Some(
            readings
                .iter()
                .map(|r| SensorView {
                    component: r.component.key(),
                    power_milliwatts: r.sample.power_mw,
                    readable: r.sample.power_mw.is_some() || r.sample.counter_uwh.is_some(),
                })
                .collect(),
        );
        let (Some(profile), Some(key)) = (&self.profile, self.key) else {
            return;
        };
        if self.meter.is_none() {
            self.meter = profile
                .registration(name)
                .and_then(|source| Meter::new(key, source, MAX_SAMPLE_GAP).ok());
        }
        let stored = match (&mut self.meter, &mut self.store) {
            (Some(meter), Some(store)) => meter.record(store, readings).is_ok(),
            _ => false,
        };
        self.outcome(name, stored);
    }

    fn flush_meter(&mut self) {
        if let (Some(meter), Some(store)) = (&mut self.meter, &mut self.store) {
            // After consent ends the store refuses the write, as it should.
            let _ = meter.flush(store);
        }
    }
}

fn limit_views(received_at_ms: i64, windows: &[LimitWindow], now: i64) -> Vec<LimitView> {
    windows
        .iter()
        .map(|window| LimitView {
            limit: window.limit.clone(),
            name: window.name.clone(),
            window_minutes: window.duration_mins,
            used_scale4: window.used_scale4,
            reset_at_ms: window.resets_at_ms,
            received_at_ms,
            stale: !(received_at_ms..=received_at_ms + LIMITS_FRESH_MS).contains(&now)
                || window.resets_at_ms.is_some_and(|reset| now >= reset),
        })
        .collect()
}

fn energy_views(groups: Vec<EnergyGroup>) -> Vec<EnergyView> {
    let (mut sensors, mut overlaps) = (HashMap::new(), HashMap::new());
    let mut index = |map: usize, id: Uuid| {
        let map = if map == 0 {
            &mut sensors
        } else {
            &mut overlaps
        };
        let next = map.len();
        *map.entry(id).or_insert(next)
    };
    groups
        .into_iter()
        .map(|group| EnergyView {
            sensor: index(0, group.sensor),
            group: index(1, group.coverage_group),
            kind: group.kind,
            bucket: group.bucket,
            microwatt_hours: group.uwh.to_string(),
            covered_seconds: group.covered_ns / 1_000_000_000,
            costs: group
                .costs
                .iter()
                .map(|(currency, micros)| CostView {
                    currency: currency.code().to_owned(),
                    micros: micros.to_string(),
                })
                .collect(),
            unpriced_microwatt_hours: group.unpriced_uwh.to_string(),
        })
        .collect()
}

/// None also when the database cannot be read, which the window shows by itself.
fn running_task(state: &State) -> Option<RunningTask> {
    let (name, started_ms) = state.store.as_ref()?.running_task().ok()??;
    Some(RunningTask { name, started_ms })
}

/// The mailbox refuses a path with a link in it, because the link could be
/// changed later. Some systems reach every home folder through one, so name the
/// real folder. The mailbox then checks each of its parents.
fn quota_directory(data_dir: &Path, id: Uuid) -> PathBuf {
    let real = match cfg!(unix) {
        true => std::fs::canonicalize(data_dir).ok(),
        // Windows would return a form that other programs may not accept.
        false => None,
    };
    let folder = format!("claude-quota-{id}");
    real.as_deref().unwrap_or(data_dir).join(folder)
}

/// Derived, so that the installation has only one secret to keep.
fn gateway_token(key: &[u8; 32], source: Uuid) -> String {
    hex(&scoped_identity(key, source, &[b"gateway-token-v1"]))
}

/// One reading of the Codex limits on its own thread, because it takes seconds.
struct LimitsReading {
    thread: JoinHandle<Result<Vec<LimitWindow>, Option<LimitsError>>>,
    cancel: Arc<AtomicBool>,
}

struct LimitsSchedule {
    reading: Option<LimitsReading>,
    /// In UTC, because the other clock can stand still while the computer sleeps.
    started_ms: Option<i64>,
    /// Until the next start.
    wait: Duration,
}

fn is_due(started_ms: Option<i64>, wait: Duration, now_ms: i64) -> bool {
    // A start in the future means that the clock was set back.
    started_ms.is_none_or(|started| !(started..started + wait.as_millis() as i64).contains(&now_ms))
}

impl LimitsSchedule {
    fn due(&self, now_ms: i64) -> bool {
        is_due(self.started_ms, self.wait, now_ms)
    }
}

struct Worker {
    config: Config,
    secrets: Arc<dyn SecretStore>,
    state: Arc<Shared>,
    signal: Receiver<Signal>,
    runtime: Option<tokio::runtime::Runtime>,
    telemetry: Option<Telemetry>,
    limits: LimitsSchedule,
    report: Option<reporting::Writing>,
}

impl Worker {
    fn run(mut self) {
        let mut scan_at = Instant::now();
        let mut sample_at = Instant::now();
        let mut busy = false;
        loop {
            let wait = if busy { Duration::ZERO } else { DRAIN_EVERY };
            let mut apply = false;
            match self.signal.recv_timeout(wait) {
                Ok(Signal::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Signal::Refresh) => {
                    apply = true;
                    scan_at = Instant::now();
                    sample_at = Instant::now();
                    self.limits.wait = LIMITS_AGAIN_AFTER;
                    lock(&self.state).report_soon();
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            let now = Instant::now();
            if apply || now >= scan_at {
                self.apply_gateways();
            }
            lock(&self.state).drain();
            self.read_limits();
            if now >= sample_at {
                sample_at = now + SAMPLE_EVERY;
                self.sample();
            }
            if now >= scan_at {
                scan_at = now + SCAN_EVERY;
                lock(&self.state).scan(&self.config);
            }
            lock(&self.state).check_alerts(now_ms());
            // One batch at a time, and only when nobody waits, so that the window
            // and other sources stay prompt during a long import.
            self.state.give_way();
            busy = lock(&self.state).import();
            if !busy {
                self.write_report();
                lock(&self.state).save_changes(&self.config.data_dir);
            }
        }
        self.shut_down();
    }

    /// Start and stop gateways to match the settings. This runs only here,
    /// because it waits on the asynchronous runtime.
    fn apply_gateways(&mut self) {
        for name in [SourceName::Ollama, SourceName::LmStudio] {
            let (wanted, running, token, settings) = {
                let state = lock(&self.state);
                let settings = state
                    .profile
                    .as_ref()
                    .and_then(|p| p.sources.get(&name))
                    .and_then(|s| s.gateway.clone());
                let source = state.profile.as_ref().and_then(|p| p.registration(name));
                let token = state
                    .key
                    .zip(source)
                    .map(|(key, source)| gateway_token(&key, source.id));
                (
                    state.enabled(name) && token.is_some(),
                    state.gateways.contains_key(&name),
                    token,
                    settings,
                )
            };
            if wanted && !running {
                let started = settings
                    .zip(token)
                    .and_then(|(settings, token)| self.start_gateway(name, &settings, &token));
                let mut state = lock(&self.state);
                let port = started.as_ref().map(|r| r.gateway.address().port());
                if let Some(started) = started {
                    state.gateways.insert(name, started);
                }
                // Keep the chosen port, because clients are configured with it.
                if let (Some(port), Some(profile)) = (port, state.profile.as_mut())
                    && let Some(gateway) = profile
                        .sources
                        .get_mut(&name)
                        .and_then(|s| s.gateway.as_mut())
                    && gateway.port != port
                {
                    gateway.port = port;
                    let _ = profile.save(&self.config.data_dir);
                }
                if port.is_some() {
                    state.failing.remove(&name);
                } else {
                    state.failing.insert(name);
                }
            } else if !wanted && running {
                self.stop_gateway(name);
            }
        }
    }

    fn start_gateway(
        &mut self,
        name: SourceName,
        settings: &GatewaySettings,
        token: &str,
    ) -> Option<RunningGateway> {
        if self.runtime.is_none() {
            self.runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("tokenmeter-gateway")
                .enable_all()
                .build()
                .ok();
        }
        let upstream = SocketAddr::from((Ipv4Addr::LOCALHOST, self.config.runtime_port(name)?));
        let (sender, observed) = queue::channel(GATEWAY_QUEUE);
        let config = GatewayConfig {
            provider: name.provider(),
            port: settings.port,
            upstream,
            token: AccessToken::from_stored(token).ok()?,
        };
        let gateway = self
            .runtime
            .as_ref()?
            .block_on(Gateway::start(config, sender))
            .ok()?;
        Some(RunningGateway {
            gateway,
            observed,
            unsaved: Vec::new(),
        })
    }

    fn stop_gateway(&mut self, name: SourceName) {
        let Some(mut running) = lock(&self.state).gateways.remove(&name) else {
            return;
        };
        // Ending the open requests adds their last observations to the queue.
        if let Some(runtime) = &self.runtime {
            runtime.block_on(running.gateway.stop());
        }
        while let Ok(request) = running.observed.try_recv() {
            running.unsaved.push(request);
        }
        let mut state = lock(&self.state);
        if !state.collecting(name) {
            return;
        }
        let source = state.profile.as_ref().and_then(|p| p.registration(name));
        let key = state.key;
        if let (Some(source), Some(key), Some(store)) = (source, key, state.store.as_mut()) {
            let _ = store_requests(store, &source, &key, now_ms(), &running.unsaved);
        }
    }

    fn sample(&mut self) {
        let identity = {
            let state = lock(&self.state);
            state
                .key
                .filter(|_| state.collecting(SourceName::Telemetry))
                .zip(state.profile.as_ref().map(|p| p.host))
        };
        let Some((key, host)) = identity else {
            self.telemetry = None;
            return;
        };
        // Reading can take a moment, so the state stays unlocked meanwhile.
        let telemetry = self
            .telemetry
            .get_or_insert_with(|| Telemetry::new(key, host));
        let readings = telemetry.read();
        lock(&self.state).measure(&readings);
    }

    /// Collect a finished reading of the Codex limits, and start one when due.
    fn read_limits(&mut self) {
        let schedule = &mut self.limits;
        if let Some(done) = schedule.reading.take_if(|r| r.thread.is_finished()) {
            let answer = done.thread.join().unwrap_or(Err(Some(LimitsError::Failed)));
            schedule.wait = match answer {
                Ok(_) => LIMITS_EVERY,
                Err(_) => (schedule.wait * 2).clamp(LIMITS_EVERY, LIMITS_AT_MOST_EVERY),
            };
            lock(&self.state).record_limits(answer);
        }
        let wanted = lock(&self.state).collecting(SourceName::CodexQuota);
        if let Some(reading) = &schedule.reading {
            if !wanted {
                reading.cancel.store(true, Ordering::Relaxed);
            }
            return;
        }
        let now = now_ms();
        if !wanted || !schedule.due(now) {
            return;
        }
        schedule.started_ms = Some(now);
        let cancel = Arc::new(AtomicBool::new(false));
        let (config, stop) = (self.config.clone(), cancel.clone());
        schedule.reading = std::thread::Builder::new()
            .name("tokenmeter-codex".into())
            .spawn(move || {
                let program = config.codex.find().ok_or(None)?;
                // In a private folder, so that no project settings apply.
                let command = limits::app_server(&program, &config.data_dir);
                limits::read(command, LIMITS_TIMEOUT, &stop).map_err(Some)
            })
            .ok()
            .map(|thread| LimitsReading { thread, cancel });
    }

    fn shut_down(mut self) {
        if let Some(reading) = self.limits.reading.take() {
            reading.cancel.store(true, Ordering::Relaxed);
            let _ = reading.thread.join();
        }
        for name in [SourceName::Ollama, SourceName::LmStudio] {
            self.stop_gateway(name);
        }
        let mut state = lock(&self.state);
        state.flush_meter();
        state.save_changes(&self.config.data_dir);
    }
}

impl Service {
    /// Continue with the user's stored choices. Before the first opt-in this
    /// reads nothing but the absence of a profile, and writes nothing. The
    /// credential store can ask the user to unlock it, so do not call this on the
    /// thread that draws the window.
    pub fn start(config: Config, secrets: Arc<dyn SecretStore>) -> Self {
        let state = Arc::new(Shared {
            state: Mutex::new(State::load(&config, secrets.as_ref())),
            waiting: AtomicUsize::new(0),
        });
        let (signal, receiver) = channel();
        let worker = Worker {
            config: config.clone(),
            secrets: secrets.clone(),
            state: state.clone(),
            signal: receiver,
            runtime: None,
            telemetry: None,
            limits: LimitsSchedule {
                reading: None,
                started_ms: None,
                wait: LIMITS_EVERY,
            },
            report: None,
        };
        let worker = std::thread::Builder::new()
            .name("tokenmeter-collector".into())
            .spawn(move || worker.run())
            .ok();
        Self {
            config,
            secrets,
            state,
            signal,
            worker: Mutex::new(worker),
        }
    }

    fn wake(&self, signal: Signal) {
        let _ = self.signal.send(signal);
    }

    /// Turn a source on, which is the user's consent, or off.
    pub fn set_enabled(&self, name: SourceName, enabled: bool) -> Result<(), ServiceError> {
        let mut state = lock(&self.state);
        if state.enabled(name) == enabled {
            return Ok(());
        }
        if enabled {
            self.turn_on(&mut state, name)?;
        } else {
            self.turn_off(&mut state, name)?;
        }
        state.failing.remove(&name);
        drop(state);
        self.wake(Signal::Refresh);
        Ok(())
    }

    fn turn_on(&self, state: &mut State, name: SourceName) -> Result<(), ServiceError> {
        let directory = &self.config.data_dir;
        let (profile, store) = state.prepare(directory, self.secrets.as_ref())?;
        let now = now_ms();
        let previous = profile.sources.get(&name).cloned();
        // A stopped quota mailbox cannot be reopened, so it gets a new identity.
        let previous = previous.filter(|_| name.in_main_store());
        let settings = match &previous {
            Some(old) => SourceSettings {
                enabled: true,
                consented_at_ms: now.max(old.consented_at_ms),
                ..old.clone()
            },
            None => SourceSettings {
                id: Uuid::new_v4(),
                scope: Uuid::new_v4(),
                enabled: true,
                consented_at_ms: now,
                gaps: Default::default(),
                // Any free port at first. It is then kept for good.
                gateway: self
                    .config
                    .runtime_port(name)
                    .map(|_| GatewaySettings { port: 0 }),
            },
        };
        let mut changed = profile.clone();
        changed.sources.insert(name, settings.clone());
        if !name.in_main_store() {
            let id = settings.id;
            collector::initialize(&quota_directory(directory, id), id)
                .map_err(|_| ServiceError::Storage)?;
        } else if previous.is_some() {
            store.set_source_consent(
                settings.id,
                settings.scope,
                Some(settings.consented_at_ms),
            )?;
        } else {
            let registration = changed.registration(name).ok_or(ServiceError::Storage)?;
            store.register_source(&registration)?;
        }
        changed.save(directory)?;
        *profile = changed;
        Ok(())
    }

    fn turn_off(&self, state: &mut State, name: SourceName) -> Result<(), ServiceError> {
        let directory = &self.config.data_dir;
        if name == SourceName::Telemetry {
            state.flush_meter();
            state.meter = None;
            state.sensors = None;
        }
        // Keep what was observed while the source was still on.
        state.drain();
        // This must work without the key: consent can always be withdrawn.
        let (Some(profile), Some(store)) = (&mut state.profile, &mut state.store) else {
            return Err(state.problem.unwrap_or(ServiceError::Storage));
        };
        let mut changed = profile.clone();
        let settings = changed
            .sources
            .get_mut(&name)
            .ok_or(ServiceError::InvalidInput)?;
        settings.enabled = false;
        // Withdraw consent in the database first. It is the check that counts.
        if name.in_main_store() {
            store.set_source_consent(settings.id, settings.scope, None)?;
        } else {
            let id = settings.id;
            collector::revoke(&quota_directory(directory, id), id)
                .map_err(|_| ServiceError::Storage)?;
        }
        changed.save(directory)?;
        *profile = changed;
        if name == SourceName::ClaudeQuota {
            state.quota = None;
        }
        if name == SourceName::CodexQuota {
            state.limits = None;
            state.limits_failure = None;
        }
        Ok(())
    }

    /// Stop recording everywhere. Gateways keep forwarding, so that the tools
    /// using them go on working.
    pub fn set_paused(&self, paused: bool) -> Result<(), ServiceError> {
        let mut state = lock(&self.state);
        if state.paused() == paused {
            return Ok(());
        }
        if paused {
            state.drain();
            state.flush_meter();
        } else {
            // Drop what passed through during the pause.
            state.drain();
        }
        let profile = state.profile.as_mut().ok_or(ServiceError::InvalidInput)?;
        let mut changed = profile.clone();
        changed.paused = paused;
        changed.save(&self.config.data_dir)?;
        *profile = changed;
        drop(state);
        self.wake(Signal::Refresh);
        Ok(())
    }

    pub fn preferences(&self) -> Preferences {
        let state = lock(&self.state);
        (state.profile.as_ref()).map_or_else(Preferences::default, |p| p.preferences.clone())
    }

    pub fn set_preferences(&self, preferences: &Preferences) -> Result<(), ServiceError> {
        if (preferences.alert_percent).is_some_and(|p| !(1..=100).contains(&p))
            || preferences.subscriptions.len() > MAX_SUBSCRIPTIONS
            || !preferences.subscriptions.iter().all(is_valid_subscription)
            || cloud_assumptions(&preferences.energy_assumptions).is_none()
        {
            return Err(ServiceError::InvalidInput);
        }
        let mut state = lock(&self.state);
        if state.profile.is_none() {
            state.prepare(&self.config.data_dir, self.secrets.as_ref())?;
        }
        let problem = state.problem.unwrap_or(ServiceError::Storage);
        let profile = state.profile.as_mut().ok_or(problem)?;
        let mut changed = profile.clone();
        let new_threshold = changed.preferences.alert_percent != preferences.alert_percent;
        if new_threshold {
            // A new threshold may alert again in the same period.
            changed.alerted.clear();
        }
        changed.preferences = preferences.clone();
        changed.save(&self.config.data_dir)?;
        *profile = changed;
        if new_threshold {
            state.alerts.clear();
        }
        Ok(())
    }

    /// The state in brief, for a tray menu.
    pub fn quick_view(&self) -> QuickView {
        let state = lock(&self.state);
        let sensors = state.sensors.as_deref().unwrap_or_default();
        QuickView {
            problem: state.problem,
            paused: state.paused(),
            any_enabled: SourceName::ALL.iter().any(|name| state.enabled(*name)),
            task: running_task(&state),
            allowances: state.allowances(now_ms()),
            sensors: (sensors.iter())
                .filter(|_| state.collecting(SourceName::Telemetry))
                .cloned()
                .collect(),
        }
    }

    /// Alerts to show now. Each is returned once.
    pub fn take_alerts(&self) -> Vec<AllowanceWindow> {
        std::mem::take(&mut lock(&self.state).alerts)
    }

    /// Whether another copy that collects into the same folder asked this one to
    /// show its window.
    pub fn take_show_request(&self) -> bool {
        let owner = lock(&self.state).lock.is_some();
        owner && std::fs::remove_file(self.config.data_dir.join(SHOW_FILE)).is_ok()
    }

    /// Ask the copy that already collects into the folder to show its window.
    /// False if there is none, or if it does not react. Call this before `start`.
    pub fn show_running_copy(data_dir: &Path, wait: Duration) -> bool {
        let request = data_dir.join(SHOW_FILE);
        if !is_locked(data_dir) || private_file(&request).is_err() {
            return false;
        }
        let deadline = Instant::now() + wait;
        while Instant::now() < deadline {
            if !request.exists() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // Withdraw it. If that fails, the other copy has just taken it.
        std::fs::remove_file(&request).is_err()
    }

    /// Look for new data now, and try a failed credential store again.
    pub fn refresh(&self) {
        lock(&self.state).retry_key(self.secrets.as_ref());
        self.wake(Signal::Refresh);
    }

    /// The access token of a gateway that is on, for the user's own client.
    pub fn gateway_token(&self, name: SourceName) -> Result<String, ServiceError> {
        let state = lock(&self.state);
        let source = state.profile.as_ref().and_then(|p| p.registration(name));
        match (source, state.key) {
            (Some(source), Some(key))
                if state.enabled(name) && self.config.runtime_port(name).is_some() =>
            {
                Ok(gateway_token(&key, source.id))
            }
            _ => Err(state.problem.unwrap_or(ServiceError::InvalidInput)),
        }
    }

    pub fn overview(&self) -> Overview {
        let state = lock(&self.state);
        Overview {
            problem: state.problem,
            paused: state.paused(),
            task: running_task(&state),
            sources: SourceName::ALL
                .map(|name| self.source_view(&state, name))
                .into(),
        }
    }

    fn source_view(&self, state: &State, name: SourceName) -> SourceView {
        let settings = state.profile.as_ref().and_then(|p| p.sources.get(&name));
        let enabled = state.enabled(name);
        let importer = state.logs.get(&name).filter(|_| enabled);
        let running = state.gateways.get(&name);
        let sensors = state.sensors.as_deref().filter(|_| enabled);
        let gateway = settings
            .filter(|s| s.enabled)
            .and_then(|s| s.gateway.as_ref())
            .zip(self.config.runtime_port(name))
            .map(|(gateway, runtime)| {
                let status = running.map(|r| r.gateway.status()).unwrap_or_default();
                GatewayView {
                    running: running.is_some(),
                    address: format!("http://{}:{}", Ipv4Addr::LOCALHOST, gateway.port),
                    runtime: format!("http://{}:{runtime}", Ipv4Addr::LOCALHOST),
                    refused: status.refused,
                    unread: status.unread,
                    unreachable: status.unreachable,
                    lost: status.lost,
                }
            });
        let source_state = if !enabled {
            SourceState::Off
        } else if state.problem.is_some() {
            SourceState::Error
        } else if state.paused() {
            SourceState::Paused
        } else if name == SourceName::CodexQuota && state.limits_failure == Some(None) {
            SourceState::ToolMissing
        } else if name == SourceName::CodexQuota
            && state.limits_failure == Some(Some(LimitsError::Unsupported))
        {
            SourceState::Unsupported
        } else if state.failing.contains(&name) {
            SourceState::Error
        } else if importer.is_some_and(|i| i.folder_missing) {
            SourceState::FolderMissing
        } else if importer.is_some_and(|i| !i.scanned || i.remaining() > 0) {
            SourceState::Importing
        } else if sensors.is_some_and(|s| s.iter().all(|sensor| !sensor.readable)) {
            SourceState::Unsupported
        } else {
            SourceState::Active
        };
        let gaps = settings.map(|s| s.gaps.clone()).unwrap_or_default();
        SourceView {
            name,
            state: source_state,
            last_success_ms: state.last_success.get(&name).copied(),
            files_remaining: importer.map_or(0, LogImporter::remaining),
            files_failed: importer.map_or(0, LogImporter::failed),
            files_without_usage: gaps.files_without_usage,
            lines_rejected: gaps.rejected,
            lines_oversized: gaps.oversized,
            gateway,
            quota: settings
                .filter(|s| s.enabled && name == SourceName::ClaudeQuota)
                .map(|s| QuotaSetup {
                    command: self.quota_command(s.id),
                    reading: (state.quota.as_ref()).and_then(|r| serde_json::to_value(r).ok()),
                }),
            limits: match &state.limits {
                Some((received, windows)) if name == SourceName::CodexQuota && enabled => {
                    limit_views(*received, windows, now_ms())
                }
                _ => Vec::new(),
            },
            sensors: sensors.unwrap_or_default().to_vec(),
        }
    }

    /// The command for Bash, Zsh and Git Bash, as documented for the helper.
    fn quota_command(&self, id: Uuid) -> Option<String> {
        let quote = |path: &Path| {
            let path = path.to_str()?;
            let path = if cfg!(windows) {
                path.replace('\\', "/")
            } else {
                path.to_owned()
            };
            (!path.contains(['\'', '\n'])).then(|| format!("'{path}'"))
        };
        let helper = quote(self.config.quota_helper.as_deref()?)?;
        let directory = quote(&quota_directory(&self.config.data_dir, id))?;
        Some(format!("{helper} capture {directory} '{id}'"))
    }

    /// Usage of every source, including sources that are now off.
    pub fn usage(&self, boundaries: &[i64]) -> Result<UsageView, ServiceError> {
        if boundaries.len() < 2 || !boundaries.is_sorted_by(|a, b| a < b) {
            return Err(ServiceError::InvalidInput);
        }
        let state = lock(&self.state);
        state.readable()?;
        let mut rows = Vec::new();
        if let (Some(profile), Some(store)) = (&state.profile, &state.store) {
            let cloud = cloud_assumptions(&profile.preferences.energy_assumptions)
                .ok_or(ServiceError::Profile)?;
            for name in SourceName::USAGE {
                let Some(settings) = profile.sources.get(&name) else {
                    continue;
                };
                let groups = store
                    .usage_breakdown(settings.scope, profile.host, boundaries, &cloud)
                    .map_err(|error| match error {
                        StoreError::Invalid => ServiceError::InvalidInput,
                        other => other.into(),
                    })?;
                rows.extend(groups.into_iter().map(|group| UsageRow::new(name, group)));
            }
        }
        Ok(UsageView {
            boundaries: boundaries.to_vec(),
            prices_checked_on: PRICES_CHECKED_ON,
            rows,
        })
    }

    pub fn energy(&self, boundaries: &[i64]) -> Result<Vec<EnergyView>, ServiceError> {
        let state = lock(&self.state);
        state.readable()?;
        let (Some(profile), Some(store)) = (&state.profile, &state.store) else {
            return Ok(Vec::new());
        };
        let groups =
            store
                .energy_breakdown(profile.host, boundaries)
                .map_err(|error| match error {
                    StoreError::Invalid => ServiceError::InvalidInput,
                    other => other.into(),
                })?;
        Ok(energy_views(groups))
    }

    /// The rate now in force for each series that has one.
    pub fn rates(&self) -> Result<Vec<RateView>, ServiceError> {
        let state = lock(&self.state);
        state.readable()?;
        let Some(store) = &state.store else {
            return Ok(Vec::new());
        };
        let mut rates = Vec::new();
        for (series, name) in [
            (RateSeries::LocalBill, RateSeriesName::Local),
            (RateSeries::CloudAssumption, RateSeriesName::Cloud),
        ] {
            if let Some(rate) = store.rate_at(series, now_ms())? {
                rates.push(RateView {
                    series: name,
                    currency: rate.currency.code().to_owned(),
                    micros_per_kwh: rate.micros_per_kwh.to_string(),
                    from_ms: rate.from_ms,
                    taxes: match rate.taxes {
                        TaxTreatment::Included => TaxName::Included,
                        TaxTreatment::Excluded => TaxName::Excluded,
                        TaxTreatment::Unknown => TaxName::Unknown,
                    },
                });
            }
        }
        Ok(rates)
    }

    /// Add a rate to one series. Earlier rates keep pricing earlier energy, and
    /// the other series is never touched.
    pub fn set_rate(&self, input: &RateInput) -> Result<(), ServiceError> {
        let micros_per_kwh =
            parse_micros(&input.price_per_kwh).ok_or(ServiceError::InvalidInput)?;
        let now = now_ms();
        let from_ms = input.from_ms.unwrap_or(now);
        if from_ms > now || from_ms < 0 {
            return Err(ServiceError::RateOrder);
        }
        let (series, source) = match input.series {
            RateSeriesName::Local => (RateSeries::LocalBill, RateSource::Bill),
            RateSeriesName::Cloud => (RateSeries::CloudAssumption, RateSource::Assumption),
        };
        let rate = ElectricityRate {
            id: Uuid::new_v4(),
            series,
            from_ms,
            currency: input
                .currency
                .parse()
                .map_err(|_| ServiceError::InvalidInput)?,
            micros_per_kwh,
            source,
            taxes: match input.taxes {
                TaxName::Included => TaxTreatment::Included,
                TaxName::Excluded => TaxTreatment::Excluded,
                TaxName::Unknown => TaxTreatment::Unknown,
            },
        };
        let mut state = lock(&self.state);
        // End open rows, so that none spans the old and the new price.
        state.flush_meter();
        let (_, store) = state.prepare(&self.config.data_dir, self.secrets.as_ref())?;
        if store
            .rate_at(series, i64::MAX)?
            .is_some_and(|current| current.from_ms >= from_ms)
        {
            return Err(ServiceError::RateOrder);
        }
        store.append_rate(&rate, now)?;
        Ok(())
    }

    /// Save aggregated usage as a new file and return its name.
    pub fn export(&self, format: ExportFormat, boundaries: &[i64]) -> Result<String, ServiceError> {
        let directory = self
            .config
            .export_dir
            .as_deref()
            .ok_or(ServiceError::Export)?;
        let view = self.usage(boundaries)?;
        let assumptions = self.preferences().energy_assumptions;
        export::write(directory, format, &view, &assumptions, now_ms())
    }

    /// Permanently delete one source's recorded history. Logs that were already
    /// read are not read again, and the tool's own files are never touched.
    pub fn delete_history(&self, name: SourceName) -> Result<usize, ServiceError> {
        let mut state = lock(&self.state);
        if name == SourceName::Telemetry {
            state.flush_meter();
        }
        state.drain();
        state.readable()?;
        let (Some(profile), Some(store)) = (state.profile.clone(), state.store.as_mut()) else {
            return Ok(0);
        };
        if name == SourceName::Telemetry {
            return Ok(store.delete_energy_history(profile.host)?);
        }
        if !SourceName::USAGE.contains(&name) {
            return Err(ServiceError::InvalidInput);
        }
        let Some(settings) = profile.sources.get(&name) else {
            return Ok(0);
        };
        Ok(store.delete_usage_history(UsageQuery {
            scope: settings.scope,
            host: profile.host,
            model: ModelSelection::Any,
            time: TimeSelection::All,
        })?)
    }
}

impl Service {
    /// Store what was observed so far, end the collector and close the database.
    /// Safe to repeat.
    pub fn stop(&self) {
        self.wake(Signal::Stop);
        let worker = self
            .worker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(worker) = worker {
            let _ = worker.join();
        }
        let mut state = lock(&self.state);
        state.problem = Some(ServiceError::NotRunning);
        state.store = None;
        state.lock = None;
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The assumptions as numbers, or None if one of them makes no sense.
fn cloud_assumptions(entries: &[EnergyAssumption]) -> Option<Vec<CloudAssumption>> {
    let range = |low: &str, high: &str| {
        let (low, high) = (parse_micros(low)?, parse_micros(high)?);
        (low <= high && high <= MAX_WH_PER_THOUSAND * 1_000_000).then_some((low, high))
    };
    let mut models = BTreeSet::new();
    let mut list = Vec::new();
    for entry in entries {
        let named = (entry.model.as_ref()).is_none_or(|m| RegistryLabel::new(m).is_ok());
        let new = models.insert(&entry.model);
        let output_nwh = range(&entry.output_low, &entry.output_high)?;
        let input_nwh = range(&entry.input_low, &entry.input_high)?;
        // A range that ends at zero would say that a model needs no energy.
        if !named || !new || !is_label(&entry.source, 120) || output_nwh.1 == 0 {
            return None;
        }
        list.push(CloudAssumption {
            model: entry.model.clone(),
            output_nwh,
            input_nwh,
        });
    }
    (list.len() <= MAX_ASSUMPTIONS).then_some(list)
}

/// A name fit to show, a known currency and an amount in plain decimals.
fn is_valid_subscription(subscription: &Subscription) -> bool {
    is_label(&subscription.name, 40)
        && subscription.currency.parse::<Currency>().is_ok()
        && parse_micros(&subscription.price_per_month).is_some()
}

/// Exact decimal price to millionths.
fn parse_micros(price: &str) -> Option<i64> {
    let (whole, fraction) = price.split_once('.').unwrap_or((price, "0"));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !digits(fraction) || whole.len() > 6 || fraction.len() > 6 {
        return None;
    }
    let whole: i64 = whole.parse().ok()?;
    let fraction: i64 = format!("{fraction:0<6}").parse().ok()?;
    Some(whole * 1_000_000 + fraction)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_are_read_again_after_a_sleep_or_a_clock_change() {
        let mut schedule = LimitsSchedule {
            reading: None,
            started_ms: None,
            wait: Duration::from_secs(300),
        };
        assert!(schedule.due(0));
        schedule.started_ms = Some(1_000_000);
        assert!(!schedule.due(1_000_000));
        assert!(!schedule.due(1_299_999));
        assert!(schedule.due(1_300_000));
        // Eight hours asleep, and a clock that was set back.
        assert!(schedule.due(29_800_000));
        assert!(schedule.due(999_999));
    }

    #[test]
    fn a_limit_is_current_only_until_it_ages_or_resets() {
        let window = |resets_at_ms| LimitWindow {
            limit: "codex".into(),
            name: None,
            used_scale4: 10_000,
            duration_mins: Some(300),
            resets_at_ms,
        };
        let stale = |resets_at_ms, now| limit_views(1_000, &[window(resets_at_ms)], now)[0].stale;
        assert!(!stale(None, 1_000));
        assert!(!stale(None, 1_000 + LIMITS_FRESH_MS));
        assert!(stale(None, 1_001 + LIMITS_FRESH_MS));
        assert!(!stale(Some(5_000), 4_999));
        assert!(stale(Some(5_000), 5_000));
        // The clock went back, so the age is unknown.
        assert!(stale(None, 999));
    }
}
