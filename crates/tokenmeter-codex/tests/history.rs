//! All responses, sessions, models, timestamps and paths in these inputs are synthetic.
use std::io::Cursor;

use serde_json::{Value, json};
use tokenmeter_codex::history::{HistoryImport, import_history};
use tokenmeter_core::log_import::ImportError;
use tokenmeter_core::storage::{
    Coverage, Provider, ScopeKind, SourceKind, SourceRegistration, Store,
};
use tokenmeter_core::usage::RegistryLabel;
use tokenmeter_core::usage_store::{ModelSelection, TimeSelection, UsageQuery, UsageSummary};
use uuid::Uuid;

fn register(store: &mut Store) -> SourceRegistration {
    let s = SourceRegistration {
        id: Uuid::from_u128(1),
        scope: Uuid::from_u128(2),
        host: Uuid::from_u128(3),
        provider: Provider::Codex,
        scope_kind: ScopeKind::UnknownIsolated,
        kind: SourceKind::Log,
        coverage: Coverage::RequestEvents,
        consented_at_ms: 0,
        adapter_version: 1,
    };
    store.register_source(&s).unwrap();
    s
}

fn request(source: &SourceRegistration, stream: u8) -> HistoryImport<'_> {
    HistoryImport {
        source,
        stream: [stream; 32],
        generation: 0,
        identity_key: &[4; 32],
        received_at_ms: 5000,
    }
}

/// The TM-005 worked example: 100 input with 20 cached, 30 output with 10 reasoning.
fn usage() -> Value {
    json!({"input_tokens":100,"cached_input_tokens":20,"cache_write_input_tokens":0,
        "output_tokens":30,"reasoning_output_tokens":10,"total_tokens":130})
}
fn record(id: &str) -> Value {
    json!({"timestamp":"1970-01-01T00:00:04.000Z","ordinal":7,"type":"token_usage_record","payload":{
        "thread_id":"PRIVATE-THREAD-CANARY","turn_id":"t","session_id":"s","root_turn_id":"r",
        "response_id":id,"model":"synthetic-model-1","usage":usage(),
        "turn_token_usage":{"input_tokens":900,"total_tokens":900},
        "thread_token_usage":{"input_tokens":9000,"total_tokens":9000}}})
}
fn reviewer(id: &str, incomplete: bool) -> Value {
    json!({"timestamp":"1970-01-01T00:00:04.500Z","ordinal":8,"type":"event_msg","payload":{
        "type":"raw_response_completed","response_id":id,"token_usage":usage(),"usage_metadata":null,
        "guardian":{"model":"synthetic-model-1","parent_turn_id":"p","incomplete_error":incomplete}}})
}
fn session_total() -> Value {
    json!({"timestamp":"1970-01-01T00:00:04.100Z","type":"event_msg","payload":{"type":"token_count",
        "info":{"last_token_usage":usage(),"total_token_usage":usage()},"rate_limits":null}})
}
fn lines(values: &[Value]) -> Cursor<Vec<u8>> {
    let mut bytes = Vec::new();
    for v in values {
        serde_json::to_writer(&mut bytes, v).unwrap();
        bytes.push(b'\n');
    }
    Cursor::new(bytes)
}
fn summary(store: &Store, s: &SourceRegistration, model: ModelSelection) -> UsageSummary {
    store
        .usage_summary(UsageQuery {
            scope: s.scope,
            host: s.host,
            model,
            time: TimeSelection::All,
        })
        .unwrap()
}

#[test]
fn one_response_counts_once_across_record_types_files_and_replays() {
    let mut db = Store::in_memory().unwrap();
    let source = register(&mut db);
    let mut child = lines(&[record("resp_a1"), session_total(), record("resp_a2")]);
    let report = import_history(&mut db, &mut child, &request(&source, 1)).unwrap();
    assert_eq!((report.import.observations, report.session_totals), (2, 1));
    // The parent file holds copies of both, plus one response found nowhere else.
    let mut parent = lines(&[
        reviewer("resp_a1", false),
        reviewer("resp_a2", false),
        reviewer("resp_b1", false),
        record("resp_a1"),
    ]);
    import_history(&mut db, &mut parent, &request(&source, 2)).unwrap();
    let mut rotated = request(&source, 2);
    rotated.generation = 1;
    import_history(&mut db, &mut parent, &rotated).unwrap();

    let all = summary(&db, &source, ModelSelection::Any);
    assert_eq!((all.canonical_events, all.included_events), (3, 3));
    assert_eq!((all.conflicted_events, all.unresolved_overlap), (0, 0));
    assert_eq!(all.input.known_sum, Some(300));
    assert_eq!(all.cache_read.known_sum, Some(60));
    assert_eq!(all.cache_write.known_sum, Some(0));
    assert_eq!(all.output.known_sum, Some(90));
    assert_eq!(all.reasoning.known_sum, Some(30));
    // 130 per response. Adding cached or reasoning tokens again would give 160.
    assert_eq!(all.total.known_sum, Some(390));
    let label = RegistryLabel::new("synthetic-model-1").unwrap();
    let model = db
        .register_model(Provider::Codex, &label, None, None)
        .unwrap();
    let known = summary(&db, &source, ModelSelection::Known(model));
    assert_eq!(known.included_events, 3);
}

#[test]
fn session_totals_alone_are_reported_as_a_gap_and_never_as_usage() {
    let mut db = Store::in_memory().unwrap();
    let source = register(&mut db);
    let mut file = lines(&[session_total(), session_total()]);
    let report = import_history(&mut db, &mut file, &request(&source, 1)).unwrap();
    assert_eq!((report.session_totals, report.import.observations), (2, 0));
    let all = summary(&db, &source, ModelSelection::Any);
    assert_eq!((all.canonical_events, all.total.known_sum), (0, None));
}

#[test]
fn missing_values_stay_unknown_and_invalid_records_are_counted() {
    let mut db = Store::in_memory().unwrap();
    let source = register(&mut db);
    let mut zero = record("resp_zero");
    for value in zero["payload"]["usage"]
        .as_object_mut()
        .unwrap()
        .values_mut()
    {
        *value = json!(0);
    }
    let mut unknown = record("resp_unknown");
    unknown["payload"]["usage"]
        .as_object_mut()
        .unwrap()
        .remove("output_tokens");
    unknown["payload"]["model"] = json!("SYNTHETIC/unsafe label");
    let mut negative = record("resp_negative");
    negative["payload"]["usage"]["input_tokens"] = json!(-1);
    let mut impossible = record("resp_impossible");
    impossible["payload"]["usage"]["reasoning_output_tokens"] = json!(31);
    let mut fraction = record("resp_fraction");
    fraction["payload"]["usage"]["input_tokens"] = json!(1.5);
    let mut undated = record("resp_undated");
    undated["timestamp"] = json!("yesterday");
    let mut empty = record("resp_empty");
    empty["payload"].as_object_mut().unwrap().remove("usage");
    let mut file = lines(&[
        zero, unknown, negative, impossible, fraction, undated, empty,
    ]);
    file.get_mut().extend_from_slice(b"not json\n");
    let report = import_history(&mut db, &mut file, &request(&source, 1))
        .unwrap()
        .import;
    assert_eq!(
        (report.observations, report.rejected, report.skipped),
        (2, 5, 1)
    );
    let all = summary(&db, &source, ModelSelection::Unknown);
    assert_eq!((all.included_events, all.output.unknown_events), (1, 1));
    let all = summary(&db, &source, ModelSelection::Any);
    assert_eq!(all.output.known_sum, Some(0));
    assert_eq!(
        (all.total.known_sum, all.total.unknown_events),
        (Some(0), 1)
    );
}

#[test]
fn disagreeing_copies_conflict_and_unidentified_copies_stay_out_of_totals() {
    let mut db = Store::in_memory().unwrap();
    let source = register(&mut db);
    let mut other = reviewer("resp_a1", false);
    other["payload"]["token_usage"]["input_tokens"] = json!(101);
    other["payload"]["token_usage"]["total_tokens"] = json!(131);
    let mut file = lines(&[
        record("resp_a1"),
        other,
        record("not a response id"),
        reviewer("resp_partial", true),
    ]);
    import_history(&mut db, &mut file, &request(&source, 1)).unwrap();
    let all = summary(&db, &source, ModelSelection::Any);
    assert_eq!((all.conflicted_events, all.unresolved_overlap), (1, 1));
    assert_eq!((all.included_events, all.incomplete_events), (1, 1));
}

#[test]
fn only_numeric_metadata_and_a_plain_model_code_reach_disk() {
    let directory = std::env::temp_dir().join(format!("tm-codex-history-{}", Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("synthetic.sqlite");
    let mut db = Store::open(&path).unwrap();
    let source = register(&mut db);
    let message = json!({"timestamp":"1970-01-01T00:00:01Z","type":"response_item","payload":{
        "type":"message","content":[{"text":"PRIVATE-PROMPT-CANARY"}]}});
    let meta = json!({"timestamp":"1970-01-01T00:00:00Z","type":"session_meta","payload":{
        "cwd":"PRIVATE-PATH-CANARY","creator_account_id":"PRIVATE-ACCOUNT-CANARY"}});
    let mut file = lines(&[meta, message, record("resp_PRIVATE_ID_CANARY")]);
    let report = import_history(&mut db, &mut file, &request(&source, 1)).unwrap();
    assert_eq!((report.import.skipped, report.import.observations), (2, 1));
    for entry in std::fs::read_dir(&directory).unwrap() {
        let content = std::fs::read(entry.unwrap().path()).unwrap();
        for marker in [
            "PRIVATE-PROMPT-CANARY",
            "PRIVATE-PATH-CANARY",
            "PRIVATE-ACCOUNT-CANARY",
            "PRIVATE-THREAD-CANARY",
            "PRIVATE_ID_CANARY",
        ] {
            assert!(
                !content
                    .windows(marker.len())
                    .any(|w| w == marker.as_bytes())
            );
        }
    }
    drop(db);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn a_source_for_another_provider_is_rejected() {
    let mut db = Store::in_memory().unwrap();
    let mut source = register(&mut db);
    source.provider = Provider::ClaudeCode;
    assert_eq!(
        import_history(&mut db, &mut lines(&[]), &request(&source, 1)),
        Err(ImportError::InvalidSource)
    );
}
