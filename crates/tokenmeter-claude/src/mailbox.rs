//! Bounded, source-bound queue between the opt-in helper and the importer.
//! A receipt remains available under the same ID until the importer acknowledges it.
use crate::statusline::{ClaudeVersion, QuotaWindow, StatusReport};
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::{fmt, path::Path, time::Duration};
use tokenmeter_core::storage::Store;
use uuid::Uuid;

#[cfg(unix)]
#[path = "mailbox/unix.rs"]
mod private;
#[cfg(windows)]
#[path = "mailbox/windows.rs"]
mod private;

pub const CAPACITY: usize = 128;
const MAILBOX_DB: &str = "receipts.sqlite3";
const CORE_DB: &str = "tokenmeter.sqlite3";
const SCHEMA: &str = "
    CREATE TABLE binding(
        singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        source BLOB NOT NULL CHECK(length(source)=16),
        active INTEGER NOT NULL CHECK(active IN (0,1)),
        last_received_ms INTEGER,
        imported_version TEXT CHECK(length(imported_version) BETWEEN 1 AND 64)
    ) STRICT;
    CREATE TABLE receipts(
        sequence INTEGER PRIMARY KEY,
        id BLOB NOT NULL UNIQUE CHECK(length(id)=16),
        received_ms INTEGER NOT NULL,
        version TEXT NOT NULL CHECK(length(version) BETWEEN 1 AND 64),
        five_present INTEGER NOT NULL CHECK(five_present IN (0,1)),
        five_used INTEGER CHECK(five_used BETWEEN 0 AND 1000000),
        five_reset INTEGER,
        seven_present INTEGER NOT NULL CHECK(seven_present IN (0,1)),
        seven_used INTEGER CHECK(seven_used BETWEEN 0 AND 1000000),
        seven_reset INTEGER,
        CHECK(five_present=1 OR (five_used IS NULL AND five_reset IS NULL)),
        CHECK(seven_present=1 OR (seven_used IS NULL AND seven_reset IS NULL))
    ) STRICT;
    PRAGMA user_version=1;";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailboxError {
    UnsafePath,
    NotInitialized,
    SourceMismatch,
    Revoked,
    InvalidReport,
    Full,
    Busy,
    OutOfOrder,
    Storage,
}
impl fmt::Display for MailboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for MailboxError {}
impl From<rusqlite::Error> for MailboxError {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Self::Busy,
            Some(ErrorCode::DiskFull) => Self::Full,
            _ => Self::Storage,
        }
    }
}
impl From<std::io::Error> for MailboxError {
    fn from(_: std::io::Error) -> Self {
        Self::UnsafePath
    }
}

pub struct PendingReport {
    pub id: Uuid,
    pub received_ms: i64,
    pub report: StatusReport,
}

pub struct Mailbox {
    conn: Connection,
    directory: private::Directory,
    source: Uuid,
}

fn active(conn: &Connection, source: Uuid) -> Result<(), MailboxError> {
    let (stored, enabled) = conn.query_row(
        "SELECT source,active FROM binding WHERE singleton=1",
        [],
        |r| Ok((r.get::<_, [u8; 16]>(0)?, r.get::<_, bool>(1)?)),
    )?;
    if stored != *source.as_bytes() {
        return Err(MailboxError::SourceMismatch);
    }
    if !enabled {
        return Err(MailboxError::Revoked);
    }
    Ok(())
}

impl Mailbox {
    /// The parent must already exist. An existing mailbox can only reopen its
    /// original active binding; it cannot be taken over by a different source.
    pub fn initialize(dir: &Path, source: Uuid) -> Result<Self, MailboxError> {
        Self::connect(dir, source, true)
    }
    pub fn open(dir: &Path, source: Uuid) -> Result<Self, MailboxError> {
        Self::connect(dir, source, false)
    }
    fn connect(path: &Path, source: Uuid, initialize: bool) -> Result<Self, MailboxError> {
        if source.is_nil() {
            return Err(MailboxError::SourceMismatch);
        }
        let directory = private::Directory::open(path, initialize)?;
        let db = directory.database(MAILBOX_DB, initialize)?;
        let mut conn = Connection::open_with_flags(
            db,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        conn.busy_timeout(Duration::from_millis(350))?;
        conn.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL; PRAGMA temp_store=MEMORY;",
        )?;
        // Retain a single bounded database and at most one short-lived rollback
        // journal. WAL would permit unbounded growth while a reader is paused.
        let journal: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
        let page_size: i64 = conn.query_row("PRAGMA page_size", [], |r| r.get(0))?;
        let max_pages: i64 = conn.query_row("PRAGMA max_page_count=64", [], |r| r.get(0))?;
        if journal != "delete" || page_size != 4096 || max_pages != 64 {
            return Err(MailboxError::Storage);
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version == 0 && initialize {
            let occupied: bool =
                tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
                    r.get(0)
                })?;
            if occupied {
                return Err(MailboxError::Storage);
            }
            tx.execute_batch(SCHEMA)?;
            tx.execute(
                "INSERT INTO binding VALUES(1,?,1,NULL,NULL)",
                [source.as_bytes()],
            )?;
        } else if version != 1 {
            return Err(MailboxError::NotInitialized);
        }
        active(&tx, source)?;
        tx.commit()?;
        Ok(Self {
            conn,
            directory,
            source,
        })
    }

    /// Use the core's normal migration and durability policies under the same
    /// verified private directory, including its WAL and shared-memory files.
    pub fn open_store(&self) -> Result<Store, MailboxError> {
        active(&self.conn, self.source)?;
        let path = self.directory.database(CORE_DB, true)?;
        Store::open(&path).map_err(|e| match e {
            tokenmeter_core::storage::StoreError::Busy => MailboxError::Busy,
            _ => MailboxError::Storage,
        })
    }

    pub fn publish(&mut self, report: &StatusReport, received_ms: i64) -> Result<(), MailboxError> {
        report.validate().map_err(|_| MailboxError::InvalidReport)?;
        if received_ms < 0 {
            return Err(MailboxError::InvalidReport);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        active(&tx, self.source)?;
        let size: i64 = tx.query_row("SELECT count(*) FROM receipts", [], |r| r.get(0))?;
        if size >= CAPACITY as i64 {
            return Err(MailboxError::Full);
        }
        if tx.execute(
            "UPDATE binding SET last_received_ms=?1 WHERE singleton=1 AND
            (last_received_ms IS NULL OR last_received_ms<=?1)",
            [received_ms],
        )? != 1
        {
            return Err(MailboxError::OutOfOrder);
        }
        let fields = |window: &Option<QuotaWindow>| {
            (
                window.is_some(),
                window.as_ref().and_then(|w| w.used_scale4),
                window.as_ref().and_then(|w| w.resets_at_ms),
            )
        };
        let (five, five_used, five_reset) = fields(&report.five_hour);
        let (seven, seven_used, seven_reset) = fields(&report.seven_day);
        let id = Uuid::new_v4();
        tx.execute(
            "INSERT INTO receipts(id,received_ms,version,five_present,five_used,five_reset,
            seven_present,seven_used,seven_reset) VALUES(?,?,?,?,?,?,?,?,?)",
            params![
                id.as_bytes(),
                received_ms,
                report.version.to_string(),
                five,
                five_used,
                five_reset,
                seven,
                seven_used,
                seven_reset
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn peek(&self, limit: usize) -> Result<Vec<PendingReport>, MailboxError> {
        active(&self.conn, self.source)?;
        let mut stmt = self.conn.prepare(
            "SELECT id,received_ms,version,five_present,five_used,five_reset,
            seven_present,seven_used,seven_reset FROM receipts ORDER BY sequence LIMIT ?",
        )?;
        let mut rows = stmt.query([limit.min(CAPACITY) as i64])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let window = |start: usize| -> Result<Option<QuotaWindow>, rusqlite::Error> {
                if r.get::<_, bool>(start)? {
                    Ok(Some(QuotaWindow {
                        used_scale4: r.get(start + 1)?,
                        resets_at_ms: r.get(start + 2)?,
                    }))
                } else {
                    Ok(None)
                }
            };
            let report = StatusReport {
                version: r
                    .get::<_, String>(2)?
                    .parse()
                    .map_err(|_| MailboxError::InvalidReport)?,
                five_hour: window(3)?,
                seven_day: window(6)?,
            };
            report.validate().map_err(|_| MailboxError::InvalidReport)?;
            out.push(PendingReport {
                id: Uuid::from_bytes(r.get(0)?),
                received_ms: r.get(1)?,
                report,
            });
        }
        Ok(out)
    }

    /// The producer version of the last acknowledged receipt. It outlives the
    /// receipt so a later read can still qualify the values already imported.
    pub fn imported_version(&self) -> Result<Option<ClaudeVersion>, MailboxError> {
        active(&self.conn, self.source)?;
        self.conn
            .query_row(
                "SELECT imported_version FROM binding WHERE singleton=1",
                [],
                |r| r.get::<_, Option<String>>(0),
            )?
            .map(|version| version.parse().map_err(|_| MailboxError::InvalidReport))
            .transpose()
    }

    /// Only the head may be acknowledged. A prior successful ACK is idempotent.
    pub fn ack(&mut self, id: Uuid) -> Result<(), MailboxError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        active(&tx, self.source)?;
        let position: Option<bool> = tx
            .query_row(
                "SELECT sequence=(SELECT min(sequence) FROM receipts)
            FROM receipts WHERE id=?",
                [id.as_bytes()],
                |r| r.get(0),
            )
            .optional()?;
        if position == Some(false) {
            return Err(MailboxError::OutOfOrder);
        }
        if position.is_some() {
            tx.execute(
                "UPDATE binding SET imported_version=(SELECT version FROM receipts WHERE id=?)
                WHERE singleton=1",
                [id.as_bytes()],
            )?;
            tx.execute("DELETE FROM receipts WHERE id=?", [id.as_bytes()])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn revoke(&mut self) -> Result<(), MailboxError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE binding SET active=0 WHERE singleton=1 AND source=?",
            [self.source.as_bytes()],
        )?;
        if changed != 1 {
            return Err(MailboxError::SourceMismatch);
        }
        tx.execute("DELETE FROM receipts", [])?;
        tx.commit()?;
        Ok(())
    }
}
