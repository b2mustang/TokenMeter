//! All messages, versions, timestamps, keys and paths in these inputs are synthetic.
use serde_json::{Value, json};
use std::io::{Cursor, Read, Seek, SeekFrom};
use tokenmeter_claude::history::{HistoryError, HistoryImport, import_history};
use tokenmeter_core::log_import::{MAX_LINE_BYTES, MAX_LINES};
use tokenmeter_core::storage::{
    Coverage, Provider, ScopeKind, SourceKind, SourceRegistration, Store,
};
use tokenmeter_core::usage::RegistryLabel;
use tokenmeter_core::usage_store::{ModelSelection, TimeSelection, UsageQuery, UsageSummary};
use uuid::Uuid;

const EXPECTED: &str = "9.8.7";

fn register(store: &mut Store) -> SourceRegistration {
    let s = SourceRegistration {
        id: Uuid::from_u128(1),
        scope: Uuid::from_u128(2),
        host: Uuid::from_u128(3),
        provider: Provider::ClaudeCode,
        scope_kind: ScopeKind::UnknownIsolated,
        kind: SourceKind::Log,
        coverage: Coverage::RequestEvents,
        consented_at_ms: 0,
        adapter_version: 1,
    };
    store.register_source(&s).unwrap();
    s
}

fn request(source: &SourceRegistration) -> HistoryImport<'_> {
    HistoryImport {
        source,
        stream: [33; 32],
        generation: 0,
        identity_key: &[4; 32],
        expected_version: Some(EXPECTED),
        received_at_ms: 5000,
    }
}

fn frame(id: &str, output: i64, stop: Option<&str>) -> Value {
    json!({"type":"assistant","version":EXPECTED,"timestamp":"1970-01-01T00:00:04Z",
        "cwd":"PRIVATE-PATH-CANARY", "message":{"id":id,"role":"assistant","stop_reason":stop,
        "model":"PRIVATE MODEL CANARY","content":[{"type":"text","text":"PRIVATE-RESPONSE-CANARY"}],
        "usage":{"input_tokens":100,"cache_read_input_tokens":60,"cache_creation_input_tokens":40,
        "cache_creation":{"ephemeral_5m_input_tokens":30,"ephemeral_1h_input_tokens":10},"output_tokens":output}}})
}

fn lines(values: Vec<Value>) -> Cursor<Vec<u8>> {
    let mut bytes = Vec::new();
    for v in values {
        serde_json::to_writer(&mut bytes, &v).unwrap();
        bytes.push(b'\n');
    }
    Cursor::new(bytes)
}

fn summary(store: &Store, s: &SourceRegistration, time: TimeSelection) -> UsageSummary {
    store
        .usage_summary(UsageQuery {
            scope: s.scope,
            host: s.host,
            model: ModelSelection::Any,
            time,
        })
        .unwrap()
}

#[test]
fn streaming_updates_reconcile_and_only_numeric_metadata_reaches_disk() {
    let directory = std::env::temp_dir().join(format!("tm-claude-history-{}", Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("synthetic.sqlite");
    let mut db = Store::open(&path).unwrap();
    let source = register(&mut db);
    let mut req = request(&source);
    let id = "msg_PRIVATE_MESSAGE_ID_CANARY";
    let last = frame(id, 25, Some("end_turn"));
    let mut user = json!({"type":"user","message":{"content":"PRIVATE-PROMPT-CANARY"}});
    user["other"] = json!({"secret":"PRIVATE-TOKEN-CANARY"});
    let mut file = lines(vec![user, frame(id, 3, None), last.clone(), last.clone()]);
    let report = import_history(&mut db, &mut file, &req).unwrap();
    assert_eq!(
        (report.complete_lines, report.skipped, report.observations),
        (4, 1, 3)
    );
    let usage = summary(
        &db,
        &source,
        TimeSelection::Between {
            start_ms: 4000,
            end_ms: 4001,
        },
    );
    assert_eq!((usage.canonical_events, usage.included_events), (1, 1));
    assert_eq!(usage.input.known_sum, Some(200));
    assert_eq!(usage.output.known_sum, Some(25));
    assert_eq!(usage.total.known_sum, Some(225));
    assert_eq!(usage.cache_read.known_sum, Some(60));
    assert_eq!(usage.cache_write.known_sum, Some(40));
    for entry in std::fs::read_dir(&directory).unwrap() {
        let content = std::fs::read(entry.unwrap().path()).unwrap();
        for marker in [
            "PRIVATE_MESSAGE_ID_CANARY",
            "PRIVATE-RESPONSE-CANARY",
            "PRIVATE MODEL CANARY",
            "PRIVATE-PATH-CANARY",
            "PRIVATE-PROMPT-CANARY",
            "PRIVATE-TOKEN-CANARY",
        ] {
            assert!(
                !content
                    .windows(marker.len())
                    .any(|w| w == marker.as_bytes())
            );
        }
    }
    drop(db);
    let mut db = Store::open(&path).unwrap();
    assert_eq!(
        import_history(&mut db, &mut file, &req)
            .unwrap()
            .observations,
        0
    );
    // Explicitly confirmed rotation, retaining the same source and identity key.
    let mut rotated = lines(vec![last]);
    assert_eq!(
        import_history(&mut db, &mut rotated, &req),
        Err(HistoryError::CheckpointMismatch)
    );
    req.generation = 1;
    import_history(&mut db, &mut rotated, &req).unwrap();
    assert_eq!(
        summary(&db, &source, TimeSelection::All).total.known_sum,
        Some(225)
    );
    drop(db);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(directory).unwrap();
}

#[test]
fn checkpoints_wait_for_newline_preserve_unknowns_and_exclude_unidentified_frames() {
    let mut db = Store::in_memory().unwrap();
    let source = register(&mut db);
    let req = request(&source);
    let mut incomplete = frame("msg_zero", 0, Some("end_turn"));
    incomplete["message"]["usage"]
        .as_object_mut()
        .unwrap()
        .remove("cache_creation_input_tokens");
    incomplete.as_object_mut().unwrap().remove("timestamp");
    let mut file = lines(vec![incomplete]);
    file.get_mut().pop();
    let pending = import_history(&mut db, &mut file, &req).unwrap();
    assert!(pending.partial_line);
    assert_eq!(pending.committed_offset, 0);
    assert!(db.cursor(source.id, &req.stream).unwrap().is_none());
    file.get_mut().push(b'\n');
    let mut unidentified = frame("unsafe missing message id", 40, None);
    unidentified["message"]
        .as_object_mut()
        .unwrap()
        .remove("id");
    file.get_mut()
        .extend(lines(vec![unidentified.clone(), unidentified]).into_inner());
    import_history(&mut db, &mut file, &req).unwrap();
    let totals = summary(&db, &source, TimeSelection::All);
    assert_eq!(totals.unresolved_overlap, 2);
    assert_eq!(totals.output.known_sum, Some(0));
    assert_eq!(totals.total.known_sum, None);
    assert_eq!(
        summary(&db, &source, TimeSelection::Unknown).included_events,
        1
    );
}

#[test]
fn invalid_records_are_counted_and_unknown_versions_do_not_advance_the_batch() {
    let mut db = Store::in_memory().unwrap();
    let source = register(&mut db);
    let mut req = request(&source);
    let mut valid = frame("msg_ok", 25, Some("tool_use"));
    let mut bad = frame("msg_negative", -9, None);
    bad["message"]["private"] = json!("SECRET-IGNORED");
    let mut file = lines(vec![bad]);
    file.get_mut().extend_from_slice(b"invalid json\n");
    file.get_mut()
        .extend(lines(vec![valid.clone()]).into_inner());
    let checked = import_history(&mut db, &mut file, &req).unwrap();
    assert_eq!(checked.rejected, 2);
    assert_eq!(checked.observations, 1);
    let old = db.cursor(source.id, &req.stream).unwrap();
    valid["version"] = json!("9.8.8");
    file.get_mut().extend(lines(vec![valid]).into_inner());
    assert_eq!(
        import_history(&mut db, &mut file, &req),
        Err(HistoryError::UnsupportedVersion)
    );
    assert_eq!(db.cursor(source.id, &req.stream).unwrap(), old);
    req.expected_version = Some("9.8.8");
    assert_eq!(
        import_history(&mut db, &mut file, &req),
        Err(HistoryError::CheckpointMismatch)
    );
    req.expected_version = Some(EXPECTED);
    req.identity_key = &[9; 32];
    assert_eq!(
        import_history(&mut db, &mut file, &req),
        Err(HistoryError::CheckpointMismatch)
    );
    req.expected_version = Some("latest");
    assert_eq!(
        import_history(&mut db, &mut file, &req),
        Err(HistoryError::UnsupportedVersion)
    );
}

#[test]
fn local_batches_bound_record_count_and_raw_line_size() {
    let mut db = Store::in_memory().unwrap();
    let source = register(&mut db);
    let req = request(&source);
    let mut file = lines((0..=MAX_LINES).map(|_| json!({"type":"user"})).collect());
    let first = import_history(&mut db, &mut file, &req).unwrap();
    assert_eq!(first.complete_lines, MAX_LINES);
    assert!(first.more);
    let second = import_history(&mut db, &mut file, &req).unwrap();
    assert_eq!(second.complete_lines, 1);
    assert!(!second.more);
    let old = db.cursor(source.id, &req.stream).unwrap();
    file.get_mut()
        .extend(std::iter::repeat_n(b'x', MAX_LINE_BYTES + 1));
    let pending = import_history(&mut db, &mut file, &req).unwrap();
    assert!(pending.partial_line && !pending.more);
    assert_eq!(db.cursor(source.id, &req.stream).unwrap(), old);
    // Once complete, the long line is reported and later records still arrive.
    file.get_mut().push(b'\n');
    file.get_mut()
        .extend(lines(vec![frame("msg_after", 25, Some("end_turn"))]).into_inner());
    let passed = import_history(&mut db, &mut file, &req).unwrap();
    assert_eq!((passed.oversized, passed.observations), (1, 1));
}

#[test]
fn any_numeric_version_is_accepted_when_none_is_pinned_and_models_are_registered() {
    let mut db = Store::in_memory().unwrap();
    let source = register(&mut db);
    let mut req = request(&source);
    req.expected_version = None;
    let mut frames = vec![];
    for (id, version, model) in [
        ("msg_a", json!("9.8.7"), "synthetic-model-1"),
        ("msg_b", json!("9.8.8"), "synthetic-model-1"),
        ("msg_c", json!("9.8.8"), "<synthetic>"),
        ("msg_d", json!("nightly"), "synthetic-model-1"),
        ("msg_e", Value::Null, "synthetic-model-1"),
    ] {
        let mut value = frame(id, 25, Some("end_turn"));
        value["version"] = version;
        value["message"]["model"] = json!(model);
        frames.push(value);
    }
    let report = import_history(&mut db, &mut lines(frames), &req).unwrap();
    assert_eq!((report.observations, report.rejected), (3, 2));
    let label = RegistryLabel::new("synthetic-model-1").unwrap();
    let id = db
        .register_model(Provider::ClaudeCode, &label, None, None)
        .unwrap();
    let count = |model| {
        db.usage_summary(UsageQuery {
            scope: source.scope,
            host: source.host,
            model,
            time: TimeSelection::All,
        })
        .unwrap()
        .included_events
    };
    assert_eq!(count(ModelSelection::Known(id)), 2);
    assert_eq!(count(ModelSelection::Unknown), 1);
}

struct Unreadable;
impl Read for Unreadable {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        panic!("source consent must precede any read")
    }
}
impl Seek for Unreadable {
    fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
        panic!("source consent must precede inspecting the file")
    }
}

#[test]
fn revoked_or_mismatched_source_is_rejected_before_inspecting_input() {
    let mut db = Store::in_memory().unwrap();
    let mut source = register(&mut db);
    let req = request(&source);
    db.set_source_consent(source.id, source.scope, None)
        .unwrap();
    assert!(import_history(&mut db, &mut Unreadable, &req).is_err());
    db.set_source_consent(source.id, source.scope, Some(0))
        .unwrap();
    source.scope = Uuid::from_u128(77);
    assert!(import_history(&mut db, &mut Unreadable, &request(&source)).is_err());
}
