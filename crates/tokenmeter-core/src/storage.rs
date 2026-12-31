//! SQLite storage for allowlisted metadata. The caller chooses a private, local
//! file and owns the connection on its storage worker.
use std::{fmt, path::Path, time::Duration};

use hmac::{Hmac, KeyInit, Mac};
use rusqlite::{Connection, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// In order. A released migration never changes, because its checksum is stored.
const MIGRATIONS: [&str; 2] = [
    include_str!("../migrations/001.sql"),
    include_str!("../migrations/002.sql"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreError {
    Invalid,
    Conflict,
    Database,
    Schema,
    Busy,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for StoreError {}
impl From<rusqlite::Error> for StoreError {
    fn from(err: rusqlite::Error) -> Self {
        match err.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
                Self::Busy
            }
            Some(rusqlite::ErrorCode::ConstraintViolation) => Self::Invalid,
            _ => Self::Database,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    ClaudeCode,
    Codex,
    Ollama,
    LmStudio,
}
impl Provider {
    pub fn key(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
            Self::Ollama => "ollama",
            Self::LmStudio => "lm_studio",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    UnknownIsolated,
    VerifiedAccount,
    LocalRuntime,
}
impl ScopeKind {
    fn key(self) -> &'static str {
        match self {
            Self::UnknownIsolated => "unknown_isolated",
            Self::VerifiedAccount => "verified_account",
            Self::LocalRuntime => "local_runtime",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Log,
    Gateway,
    SupportedApi,
    Manual,
    Statusline,
}
impl SourceKind {
    fn key(self) -> &'static str {
        match self {
            Self::Log => "log",
            Self::Gateway => "gateway",
            Self::SupportedApi => "supported_api",
            Self::Manual => "manual",
            Self::Statusline => "statusline",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    RequestEvents,
    AccountSummary,
    Quota,
    Telemetry,
}
impl Coverage {
    fn key(self) -> &'static str {
        match self {
            Self::RequestEvents => "request_events",
            Self::AccountSummary => "account_summary",
            Self::Quota => "quota",
            Self::Telemetry => "telemetry",
        }
    }
}

pub struct SourceRegistration {
    pub id: Uuid,
    pub scope: Uuid,
    pub host: Uuid,
    pub provider: Provider,
    pub scope_kind: ScopeKind,
    pub kind: SourceKind,
    pub coverage: Coverage,
    pub consented_at_ms: i64,
    pub adapter_version: u32,
}

/// Hash only stable provider IDs or stream identifiers, never message content.
/// The caller manages the 256-bit key outside SQLite. The UUID identifies the
/// collision domain (source for native observations, scope for shared aliases).
pub fn scoped_identity(key: &[u8; 32], namespace: Uuid, fields: &[&[u8]]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("fixed-size HMAC key");
    mac.update(b"TokenMeter identity v1");
    mac.update(namespace.as_bytes());
    for field in fields {
        mac.update(&(field.len() as u64).to_be_bytes());
        mac.update(field);
    }
    mac.finalize().into_bytes().into()
}

fn checksum(migration: &str) -> String {
    use fmt::Write;
    let mut text = String::with_capacity(64);
    for byte in Sha256::digest(migration.as_bytes()) {
        write!(&mut text, "{byte:02x}").expect("formatting into a String");
    }
    text
}

pub struct Store {
    pub(crate) conn: Connection,
}
impl Store {
    pub fn in_memory() -> Result<Self, StoreError> {
        Self::initialize(Connection::open_in_memory()?, false)
    }
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let flags =
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_CREATE;
        Self::initialize(Connection::open_with_flags(path, flags)?, true)
    }
    fn initialize(mut conn: Connection, file: bool) -> Result<Self, StoreError> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "trusted_schema", "OFF")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let has_metadata: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='schema_migrations')",
            [], |row| row.get(0))?;
        let applied: Vec<(i64, String)> = if has_metadata {
            let mut statement =
                tx.prepare("SELECT version,checksum FROM schema_migrations ORDER BY version")?;
            let rows = statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<Result<_, _>>()?
        } else {
            let occupied: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%')",
                [],
                |r| r.get(0),
            )?;
            if occupied {
                return Err(StoreError::Schema);
            }
            Vec::new()
        };
        // More than are known here, or none, was not written by this version.
        if applied.len() > MIGRATIONS.len() || (has_metadata && applied.is_empty()) {
            return Err(StoreError::Schema);
        }
        for (index, migration) in MIGRATIONS.iter().enumerate() {
            let version = index as i64 + 1;
            let checksum = checksum(migration);
            match applied.get(index) {
                Some(stored) if *stored == (version, checksum.clone()) => {}
                Some(_) => return Err(StoreError::Schema),
                None => {
                    tx.execute_batch(migration)?;
                    tx.execute("INSERT INTO schema_migrations(version,checksum,applied_at_ms) VALUES(?,?,CAST(unixepoch('subsec')*1000 AS INTEGER))", params![version, checksum])?;
                }
            }
        }
        tx.commit()?;
        if file {
            let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
            if !mode.eq_ignore_ascii_case("wal") {
                return Err(StoreError::Database);
            }
        }
        Ok(Self { conn })
    }

    /// Register an explicitly consented source. A source UUID cannot later be
    /// rebound to a different account, provider, host or coverage category.
    pub fn register_source(&mut self, source: &SourceRegistration) -> Result<(), StoreError> {
        if source.adapter_version == 0 {
            return Err(StoreError::Invalid);
        }
        let local = matches!(source.provider, Provider::Ollama | Provider::LmStudio);
        if (local && source.scope_kind == ScopeKind::VerifiedAccount)
            || (!local && source.scope_kind == ScopeKind::LocalRuntime)
        {
            return Err(StoreError::Invalid);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let host = source.host.to_string();
        let scope = source.scope.to_string();
        let id = source.id.to_string();
        let at = source.consented_at_ms;
        tx.execute("INSERT INTO hosts(host_id,os_family,architecture,created_at_ms) VALUES(?1,?2,?3,?4) ON CONFLICT(host_id) DO NOTHING",
            params![host, std::env::consts::OS, std::env::consts::ARCH, at])?;
        tx.execute("INSERT INTO account_scopes(scope_id,provider_id,kind,created_at_ms) VALUES(?,?,?,?) ON CONFLICT(scope_id) DO NOTHING",
            params![scope,source.provider.key(),source.scope_kind.key(),at])?;
        let valid: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM account_scopes WHERE scope_id=? AND provider_id=? AND kind=?)", params![scope,source.provider.key(),source.scope_kind.key()], |r| r.get(0))?;
        if !valid {
            return Err(StoreError::Conflict);
        }
        if source.scope_kind == ScopeKind::LocalRuntime {
            let other_host: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM collection_sources WHERE scope_id=? AND host_id<>?)",
                params![scope, host],
                |r| r.get(0),
            )?;
            if other_host {
                return Err(StoreError::Conflict);
            }
        }
        if source.scope_kind == ScopeKind::UnknownIsolated {
            let shared: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM collection_sources WHERE scope_id=? AND source_id<>?)",
                params![scope, id],
                |r| r.get(0),
            )?;
            if shared {
                return Err(StoreError::Conflict);
            }
        }
        let version = source.adapter_version.to_string();
        tx.execute("INSERT INTO collection_sources(source_id,scope_id,host_id,source_kind,adapter_version,coverage_kind,enabled,consented_at_ms,created_at_ms) VALUES(?1,?2,?3,?4,?5,?6,1,?7,?7) ON CONFLICT(source_id) DO NOTHING",
            params![id,scope,host,source.kind.key(),version,source.coverage.key(),at])?;
        let matches: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM collection_sources WHERE source_id=? AND scope_id=? AND host_id=? AND source_kind=? AND adapter_version=? AND coverage_kind=?)",
            params![id,scope,host,source.kind.key(),version,source.coverage.key()],|r|r.get(0))?;
        if !matches {
            return Err(StoreError::Conflict);
        }
        tx.commit()?;
        Ok(())
    }

    /// Check the persisted binding before a collector opens or reads an input.
    /// Writers also recheck consent in their transaction.
    pub fn require_source(&self, source: &SourceRegistration) -> Result<(), StoreError> {
        let enabled = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM collection_sources s JOIN account_scopes a USING(scope_id)
             WHERE s.source_id=? AND s.scope_id=? AND s.host_id=? AND s.source_kind=? AND s.coverage_kind=?
               AND s.adapter_version=? AND a.provider_id=? AND a.kind=? AND s.enabled=1 AND s.consented_at_ms IS NOT NULL)",
            params![source.id.to_string(), source.scope.to_string(), source.host.to_string(),
                source.kind.key(), source.coverage.key(), source.adapter_version.to_string(),
                source.provider.key(), source.scope_kind.key()],
            |row| row.get::<_, bool>(0),
        )?;
        if enabled {
            Ok(())
        } else {
            Err(StoreError::Invalid)
        }
    }

    /// Pause a source with None, or resume it with a fresh explicit consent
    /// time. Keep its identity and high-water cursors across both operations.
    pub fn set_source_consent(
        &mut self,
        source: Uuid,
        scope: Uuid,
        consented_at_ms: Option<i64>,
    ) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE collection_sources SET enabled=(?1 IS NOT NULL),
                consented_at_ms=coalesce(?1,consented_at_ms)
             WHERE source_id=?2 AND scope_id=?3 AND (?1 IS NULL OR ?1>=consented_at_ms)",
            params![consented_at_ms, source.to_string(), scope.to_string()],
        )?;
        if changed == 0 {
            return Err(StoreError::Conflict);
        }
        Ok(())
    }
}
