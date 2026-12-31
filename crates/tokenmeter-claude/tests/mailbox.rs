use std::{fs, path::PathBuf};
use tokenmeter_claude::{
    mailbox::{CAPACITY, Mailbox, MailboxError},
    statusline::{StatusReport, parse_statusline},
};
use uuid::Uuid;

struct Fixture {
    dir: PathBuf,
    source: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let source = Uuid::new_v4();
        let dir = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("TokenMeter fixture {source}"));
        Self { dir, source }
    }
    fn init(&self) -> Mailbox {
        Mailbox::initialize(&self.dir, self.source).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if self.dir.exists() {
            fs::remove_dir_all(&self.dir).unwrap();
        }
    }
}
fn report() -> StatusReport {
    parse_statusline(br#"{"version":"2.1.90","rate_limits":{"five_hour":{"used_percentage":0}},"unknown":"SYNTHETIC-DISCARDED"}"#.as_slice()).unwrap()
}

#[test]
fn bounded_queue_survives_restart_and_revoke_invalidates_open_writers() {
    let f = Fixture::new();
    let mut db = f.init();
    for i in 0..CAPACITY {
        db.publish(&report(), i as i64).unwrap();
    }
    assert_eq!(db.publish(&report(), 1000), Err(MailboxError::Full));
    let list = db.peek(usize::MAX).unwrap();
    assert_eq!(list.len(), CAPACITY);
    assert_eq!(db.ack(list[1].id), Err(MailboxError::OutOfOrder));
    drop(db);
    let mut consumer = Mailbox::open(&f.dir, f.source).unwrap();
    assert_eq!(consumer.peek(1).unwrap()[0].id, list[0].id);
    consumer.ack(list[0].id).unwrap();
    consumer.ack(list[0].id).unwrap();
    assert_eq!(
        consumer.publish(&report(), 1),
        Err(MailboxError::OutOfOrder)
    );
    let mut writer = Mailbox::open(&f.dir, f.source).unwrap();
    assert_eq!(
        Mailbox::open(&f.dir, Uuid::new_v4()).err(),
        Some(MailboxError::SourceMismatch)
    );
    consumer.revoke().unwrap();
    assert_eq!(writer.publish(&report(), 1000), Err(MailboxError::Revoked));
    assert_eq!(
        Mailbox::initialize(&f.dir, f.source).err(),
        Some(MailboxError::Revoked)
    );
}

#[test]
fn imported_version_follows_acknowledged_receipts_across_restart() {
    let f = Fixture::new();
    let mut db = f.init();
    let newer = parse_statusline(br#"{"version":"2.1.339"}"#.as_slice()).unwrap();
    db.publish(&report(), 1).unwrap();
    db.publish(&newer, 2).unwrap();
    assert_eq!(db.imported_version(), Ok(None));
    let list = db.peek(CAPACITY).unwrap();
    db.ack(list[0].id).unwrap();
    assert_eq!(db.imported_version(), Ok(Some(report().version)));
    db.ack(list[1].id).unwrap();
    // Repeating an earlier ACK must not disturb the recorded version.
    db.ack(list[0].id).unwrap();
    drop(db);
    let mut db = Mailbox::open(&f.dir, f.source).unwrap();
    assert_eq!(db.imported_version(), Ok(Some(newer.version)));
    db.revoke().unwrap();
    assert_eq!(db.imported_version(), Err(MailboxError::Revoked));
}

#[test]
fn concurrent_publishers_preserve_separate_atomic_receipts() {
    let f = Fixture::new();
    let reader = f.init();
    let writers = (0..4)
        .map(|_| Mailbox::open(&f.dir, f.source).unwrap())
        .collect::<Vec<_>>();
    let barrier = std::sync::Barrier::new(writers.len());
    std::thread::scope(|scope| {
        for mut writer in writers {
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                // A callback gives up quickly when a slow disk keeps the others
                // waiting. It must then have stored nothing.
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
                while let Err(error) = writer.publish(&report(), 1) {
                    assert_eq!(error, MailboxError::Busy);
                    assert!(std::time::Instant::now() < deadline);
                }
            });
        }
    });
    let ids = reader
        .peek(CAPACITY)
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(ids.len(), 4);
}

#[test]
fn existing_hardlinked_database_is_rejected_before_open() {
    let f = Fixture::new();
    drop(f.init());
    fs::hard_link(f.dir.join("receipts.sqlite3"), f.dir.join("alias")).unwrap();
    assert_eq!(
        Mailbox::open(&f.dir, f.source).err(),
        Some(MailboxError::UnsafePath)
    );
}

#[cfg(unix)]
#[test]
fn broad_permissions_and_symlinked_sidecars_are_rejected() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let f = Fixture::new();
    drop(f.init());
    fs::set_permissions(&f.dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        Mailbox::open(&f.dir, f.source).err(),
        Some(MailboxError::UnsafePath)
    );
    fs::set_permissions(&f.dir, fs::Permissions::from_mode(0o700)).unwrap();
    symlink(
        f.dir.join("receipts.sqlite3"),
        f.dir.join("receipts.sqlite3-journal"),
    )
    .unwrap();
    assert_eq!(
        Mailbox::open(&f.dir, f.source).err(),
        Some(MailboxError::UnsafePath)
    );
}
