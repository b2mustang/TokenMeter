//! Synthetic SQL-level checks at the persistence boundary.
use rusqlite::{Connection, ErrorCode, params};
use tokenmeter_core::storage::{Store, StoreError};
use uuid::Uuid;

const MIGRATION: &str = include_str!("../migrations/001.sql");

#[test]
fn file_migration_reopens_without_replacing_data_and_rejects_unknown_metadata() {
    let directory = std::env::temp_dir().join(format!("tokenmeter-schema-test-{}", Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("synthetic.sqlite");
    drop(Store::open(&path).unwrap());
    let db = Connection::open(&path).unwrap();
    let checksum: String = db
        .query_row(
            "SELECT checksum FROM schema_migrations WHERE version=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(checksum.len(), 64);
    db.execute("INSERT INTO hosts(host_id,os_family,architecture,created_at_ms) VALUES ('fixture','windows','x86_64',1)", []).unwrap();
    drop(db);

    drop(Store::open(&path).unwrap());
    let db = Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM schema_migrations", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        db.query_row("SELECT host_id FROM hosts", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "fixture"
    );
    // An altered, a future, a missing or no migration at all.
    let restore = format!("UPDATE schema_migrations SET checksum='{checksum}' WHERE version=1");
    for (change, undo) in [
        (
            "UPDATE schema_migrations SET checksum='altered' WHERE version=1",
            restore.as_str(),
        ),
        (
            "INSERT INTO schema_migrations VALUES (3,'future',2)",
            "DELETE FROM schema_migrations WHERE version=3",
        ),
        (
            "UPDATE schema_migrations SET version=9 WHERE version=1",
            "UPDATE schema_migrations SET version=1 WHERE version=9",
        ),
        (
            "CREATE TABLE kept AS SELECT * FROM schema_migrations; DELETE FROM schema_migrations",
            "INSERT INTO schema_migrations SELECT * FROM kept; DROP TABLE kept",
        ),
    ] {
        db.execute_batch(change).unwrap();
        assert_eq!(
            Store::open(&path).err(),
            Some(StoreError::Schema),
            "{change}"
        );
        db.execute_batch(undo).unwrap();
    }
    drop(db);
    drop(Store::open(&path).unwrap());

    let foreign_path = directory.join("foreign.sqlite");
    Connection::open(&foreign_path)
        .unwrap()
        .execute("CREATE TABLE unrelated(value INTEGER)", [])
        .unwrap();
    assert_eq!(Store::open(&foreign_path).err(), Some(StoreError::Schema));
    let foreign = Connection::open(foreign_path).unwrap();
    let journal: String = foreign
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(journal, "delete");
    assert_eq!(
        foreign
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type='table'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    drop(foreign);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_database_of_the_first_version_is_upgraded_once_and_keeps_its_data() {
    let path = std::env::temp_dir().join(format!("tm-upgrade-{}.sqlite", Uuid::new_v4()));
    drop(Store::open(&path).unwrap());
    let db = Connection::open(&path).unwrap();
    // What the first version left behind.
    db.execute_batch(
        "DROP TABLE task_periods; DROP TABLE tasks; DELETE FROM schema_migrations WHERE version=2;
         INSERT INTO hosts(host_id,os_family,architecture,created_at_ms) VALUES ('fixture','linux','x86_64',1);",
    )
    .unwrap();
    // A failed upgrade changes nothing.
    db.execute_batch("CREATE TABLE task_periods(other INTEGER)")
        .unwrap();
    assert!(Store::open(&path).is_err());
    let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(*) FROM schema_migrations"), 1);
    let tasks = "SELECT count(*) FROM sqlite_schema WHERE name='tasks'";
    assert_eq!(count(tasks), 0);
    db.execute_batch("DROP TABLE task_periods").unwrap();
    for _ in 0..2 {
        let mut store = Store::open(&path).unwrap();
        store.start_task("Synthetic", 5).unwrap();
        assert_eq!(count("SELECT max(version) FROM schema_migrations"), 2);
        assert_eq!(count("SELECT count(*) FROM schema_migrations"), 2);
        assert_eq!(count("SELECT count(*) FROM hosts"), 1);
        assert_eq!(count("SELECT count(*) FROM tasks"), 1);
    }
    drop(db);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

#[test]
fn partially_failed_migration_rolls_back_its_ddl_and_seeds() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute("CREATE TABLE sensors (old_version INTEGER)", [])
        .unwrap();
    let tx = db.transaction().unwrap();
    assert!(tx.execute_batch(MIGRATION).is_err());
    tx.rollback().unwrap();
    let remaining: String = db
        .query_row(
            "SELECT group_concat(name) FROM sqlite_schema WHERE type='table'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(remaining, "sensors");
}

fn database() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF;")
        .unwrap();
    db.execute_batch(MIGRATION).unwrap();
    db.execute_batch(
        "INSERT INTO hosts(host_id,os_family,architecture,created_at_ms) VALUES
            ('host','linux','x86_64',0), ('other_host','macos','aarch64',0);
         INSERT INTO account_scopes(scope_id,provider_id,kind,created_at_ms) VALUES
            ('scope','claude_code','verified_account',0), ('isolated','codex','unknown_isolated',0);
         INSERT INTO collection_sources VALUES
            ('source','scope','host','log','1','request_events',1,0,0),
            ('other','isolated','host','log','1','request_events',1,0,0),
            ('remote_host','scope','other_host','log','1','request_events',1,0,0),
            ('summary','scope','host','supported_api','1','account_summary',1,0,0),
            ('telemetry','scope','host','supported_api','1','telemetry',1,0,0),
            ('quota','scope','host','statusline','1','quota',1,0,0);
         INSERT INTO models(model_id,provider_id,model_key) VALUES ('foreign_model','codex','synthetic');
         INSERT INTO usage_events(event_id,scope_id,host_id,observed_at_ms,event_kind,outcome,
            normalization_version,quality,revision,created_at_ms,updated_at_ms) VALUES
            ('event','scope','host',3,'request','partial','1','partial',1,3,3);",
    )
    .unwrap();
    db
}

fn rejects(db: &Connection, sql: &str) {
    assert_eq!(
        db.execute_batch(sql).unwrap_err().sqlite_error_code(),
        Some(ErrorCode::ConstraintViolation),
        "{sql}"
    );
}

#[test]
fn strict_types_missing_metrics_and_integer_boundaries() {
    let db = database();
    let non_strict: i64 = db
        .query_row(
            "SELECT count(*) FROM pragma_table_list WHERE name NOT LIKE 'sqlite_%' AND strict<>1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(non_strict, 0);
    db.execute_batch("UPDATE usage_events SET input_total=9223372036854775807, output_total=0, normalized_total=9223372036854775807").unwrap();
    // A floating-point comparison would round MAX + 1 down to the same value.
    rejects(&db, "UPDATE usage_events SET output_total=1");
    rejects(&db, "UPDATE usage_events SET normalized_total=NULL");
    rejects(&db, "UPDATE usage_events SET input_uncached=-1");
    rejects(&db, "UPDATE usage_events SET quality='guessed'");
    rejects(&db, "UPDATE usage_events SET cache_read=0.5");
    rejects(
        &db,
        "UPDATE usage_events SET cache_read=9223372036854775807, cache_write=1",
    );
    rejects(
        &db,
        "UPDATE usage_events SET cache_write=8, cache_write_5m=6, cache_write_1h=3",
    );
    db.execute_batch("UPDATE usage_events SET input_total=NULL, normalized_total=NULL")
        .unwrap();
    let values = db
        .query_row(
            "SELECT input_total,output_total,normalized_total FROM usage_events",
            [],
            |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(values, (None, Some(0), None));
}

#[test]
fn source_host_account_model_and_coverage_cannot_cross() {
    let db = database();
    rejects(
        &db,
        "INSERT INTO collection_sources VALUES ('also_isolated','isolated','host','log','1','request_events',1,0,0)",
    );
    rejects(
        &db,
        "INSERT INTO collection_sources VALUES ('no_consent','scope','host','log','1','request_events',1,NULL,0)",
    );
    rejects(
        &db,
        "UPDATE collection_sources SET host_id='other_host' WHERE source_id='source'",
    );
    rejects(&db, "UPDATE usage_events SET model_id='foreign_model'");
    rejects(&db, "UPDATE usage_events SET scope_id='isolated'");
    rejects(
        &db,
        "INSERT INTO event_aliases VALUES ('isolated','host','request',zeroblob(32),'event')",
    );
    let observation = "INSERT INTO event_observations(observation_id,event_id,source_id,source_event_digest,
        revision,observed_at_ms,adapter_version,semantics_key,field_presence_mask,sanitized_metrics_digest)
        VALUES ('observation','event',?1,zeroblob(32),1,0,'1','v1',0,zeroblob(32))";
    for incompatible_source in ["other", "remote_host", "summary", "quota"] {
        assert_eq!(
            db.execute(observation, [incompatible_source])
                .unwrap_err()
                .sqlite_error_code(),
            Some(ErrorCode::ConstraintViolation)
        );
    }
    db.execute(observation, ["source"]).unwrap();
    db.execute_batch("INSERT INTO account_usage_buckets VALUES ('bucket','summary','token_count',0,20,NULL,'total',17,'tokens',20,1)").unwrap();
    rejects(&db, "UPDATE account_usage_buckets SET source_id='source'");
    rejects(
        &db,
        "UPDATE account_usage_buckets SET dimension_key='untracked_model'",
    );
}

#[test]
fn quota_windows_allow_independent_observations_and_distinct_receipt_time() {
    let db = database();
    let insert = "INSERT INTO quota_snapshots(snapshot_id,source_id,scope_id,metric_key,window_key,
        dimension_key,unit,scale,used_value,observed_at_ms,received_at_ms,last_distinct_at_ms,
        collection_mode,status,source_snapshot_digest)
        VALUES (?1,'quota','scope','used',?2,'total','percent',4,642500,10,12,10,'automatic','available',zeroblob(32))";
    db.execute(insert, ["five", "5h"]).unwrap();
    db.execute(insert, ["seven", "7d"]).unwrap();
    assert_eq!(
        db.execute(insert, ["replay", "5h"])
            .unwrap_err()
            .sqlite_error_code(),
        Some(ErrorCode::ConstraintViolation)
    );
    rejects(&db, "UPDATE quota_snapshots SET status='unavailable'");
    rejects(&db, "UPDATE quota_snapshots SET scale=2");
    rejects(&db, "UPDATE quota_snapshots SET used_value=1000001");
    rejects(&db, "UPDATE quota_snapshots SET collection_mode='manual'");
    rejects(&db, "UPDATE quota_snapshots SET last_distinct_at_ms=13");
    rejects(&db, "UPDATE quota_snapshots SET provider_measured_at_ms=13");
    db.execute_batch(
        "UPDATE quota_snapshots SET unit='credits',scale=2,total_value=10,used_value=15;
        UPDATE quota_snapshots SET total_value=NULL,used_value=NULL,status='unavailable';",
    )
    .unwrap();
}

#[test]
fn rate_series_and_energy_provenance_survive_event_history_deletion() {
    let db = database();
    db.execute_batch(
        "INSERT INTO sensors(sensor_id,source_id,host_id,kind,scope_key,coverage_group,method_key,source_version,created_at_ms)
            VALUES ('wall','telemetry','host','system_wall','wall','system','synthetic','1',0);
         INSERT INTO energy_methods(method_id,kind,method_key,version) VALUES
            ('wall_method','local_integrated','fixture_wall','1'),('model','user_assumption','fixture_cloud','1');
         INSERT INTO energy_estimates(energy_id,energy_key,kind,host_id,sensor_id,method_id,scope_key,start_at_ms,
            end_at_ms,measured_uwh,status,revision,calculated_at_ms)
            VALUES ('local',zeroblob(32),'local','host','wall','wall_method','wall',0,100,100000000,'available',1,100);
         INSERT INTO energy_estimates(energy_id,energy_key,kind,event_id,method_id,scope_key,
            low_uwh,high_uwh,status,revision,calculated_at_ms)
            VALUES ('cloud',x'0101010101010101010101010101010101010101010101010101010101010101',
              'cloud','event','model','scope',500000000,1500000000,'available',1,100);
         INSERT INTO electricity_rates VALUES
            ('local1','local_bill',0,'USD',150000,'user_bill','included',NULL,0),
            ('cloud1','cloud_assumption',0,'EUR',80000,'user_assumption','unknown',NULL,0),
            ('local2','local_bill',100,'USD',200000,'user_bill','included',NULL,100);
         INSERT INTO event_aliases VALUES ('scope','host','request',zeroblob(32),'event');
         INSERT INTO event_observations(observation_id,event_id,source_id,source_event_digest,revision,observed_at_ms,
            adapter_version,semantics_key,field_presence_mask,sanitized_metrics_digest)
            VALUES ('observation','event','source',zeroblob(32),1,0,'1','v1',0,zeroblob(32));
         INSERT INTO ingest_cursors(source_id,stream_digest,generation,committed_offset,parser_version,state_version,updated_at_ms)
            VALUES ('source',zeroblob(32),0,17,'1',1,100);",
    ).unwrap();
    let cost = "INSERT INTO electricity_costs(cost_id,energy_id,energy_revision,rate_id,rate_series,currency,
        low_microcurrency,high_microcurrency,status,calculation_version,calculated_at_ms,segment_key)
        VALUES (?1,?2,1,?3,?4,?5,?6,?7,'available','1',100,'whole')";
    for (id, energy, rate, series, currency) in [
        ("wrong_series", "local", "cloud1", "cloud_assumption", "EUR"),
        (
            "wrong_currency",
            "cloud",
            "cloud1",
            "cloud_assumption",
            "USD",
        ),
    ] {
        assert_eq!(
            db.execute(cost, params![id, energy, rate, series, currency, 1, 1])
                .unwrap_err()
                .sqlite_error_code(),
            Some(ErrorCode::ConstraintViolation)
        );
    }
    db.execute(
        cost,
        params![
            "local_cost",
            "local",
            "local1",
            "local_bill",
            "USD",
            15000,
            15000
        ],
    )
    .unwrap();
    db.execute(
        cost,
        params![
            "cloud_cost",
            "cloud",
            "cloud1",
            "cloud_assumption",
            "EUR",
            40000,
            120000
        ],
    )
    .unwrap();
    rejects(&db, "UPDATE electricity_rates SET micros_per_kwh=1");
    rejects(
        &db,
        "INSERT INTO electricity_rates VALUES ('retro','local_bill',99,'USD',1,'user_bill','included',NULL,100)",
    );
    rejects(
        &db,
        "UPDATE energy_estimates SET low_uwh=2000000000 WHERE energy_id='cloud'",
    );
    rejects(
        &db,
        "UPDATE energy_estimates SET covered_duration_ns=20,requested_duration_ns=10 WHERE energy_id='local'",
    );
    db.execute_batch("DELETE FROM usage_events WHERE event_id='event'")
        .unwrap();
    for query in [
        "SELECT count(*)=0 FROM event_aliases",
        "SELECT count(*)=0 FROM event_observations",
        "SELECT count(*)=1 AND min(energy_id)='local' FROM energy_estimates",
        "SELECT count(*)=1 AND min(cost_id)='local_cost' FROM electricity_costs",
        "SELECT count(*)=3 FROM electricity_rates",
        "SELECT committed_offset=17 FROM ingest_cursors",
        "SELECT NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
    ] {
        assert!(
            db.query_row(query, [], |r| r.get::<_, bool>(0)).unwrap(),
            "{query}"
        );
    }
}
