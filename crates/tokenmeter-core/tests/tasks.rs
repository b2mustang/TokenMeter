//! Named tasks, their periods and the synthetic usage recorded in them.
use tokenmeter_core::storage::*;
use tokenmeter_core::usage::{ReportedUsage, UsageSemantics};
use tokenmeter_core::usage_store::*;
use uuid::Uuid;

type Periods = Vec<(i64, Option<i64>)>;

fn names(db: &Store) -> Vec<(String, Periods)> {
    let tasks = db.tasks().unwrap().into_iter();
    tasks.map(|t| (t.name, t.periods)).collect()
}

#[test]
fn one_task_runs_at_a_time_and_a_known_name_is_continued() {
    let mut db = Store::in_memory().unwrap();
    assert_eq!(db.tasks(), Ok(vec![]));
    assert_eq!(db.running_task(), Ok(None));
    assert_eq!(db.stop_task(5), Ok(false));

    let first = db.start_task("Login page", 100).unwrap();
    assert_eq!(db.running_task(), Ok(Some(("Login page".into(), 100))));
    // Starting it again changes nothing.
    assert_eq!(db.start_task("Login page", 150), Ok(first));
    let second = db.start_task("Tests", 200).unwrap();
    assert_ne!(first, second);
    assert_eq!(db.running_task(), Ok(Some(("Tests".into(), 200))));
    // The same name in other letters is the same task.
    assert_eq!(db.start_task("LOGIN page", 300), Ok(first));
    assert_eq!(db.stop_task(400), Ok(true));
    assert_eq!(db.stop_task(401), Ok(false));
    let expected = [
        (
            "Login page".to_owned(),
            vec![(100, Some(200)), (300, Some(400))],
        ),
        ("Tests".to_owned(), vec![(200, Some(300))]),
    ];
    assert_eq!(names(&db), expected);

    assert_eq!(db.delete_task(first), Ok(true));
    assert_eq!(db.delete_task(first), Ok(false));
    assert_eq!(names(&db), expected[1..]);
    for bad in ["", &"x".repeat(81)] {
        assert_eq!(db.start_task(bad, 500), Err(StoreError::Invalid));
    }
    // A refused start leaves the running task alone.
    db.start_task("Tests", 500).unwrap();
    assert!(db.start_task("", 600).is_err());
    assert_eq!(db.running_task(), Ok(Some(("Tests".into(), 500))));
}

#[test]
fn a_clock_that_goes_back_never_breaks_or_doubles_a_task() {
    let mut db = Store::in_memory().unwrap();
    db.start_task("A", 1_000).unwrap();
    // Stopped in the past, then continued in the past.
    assert_eq!(db.stop_task(400), Ok(true));
    assert_eq!(names(&db)[0].1, [(1_000, Some(1_001))]);
    db.start_task("A", 500).unwrap();
    assert_eq!(names(&db)[0].1, [(1_000, None)]);
    assert_eq!(db.tasks().unwrap()[0].spans(900), []);
    db.stop_task(1_500).unwrap();
    // Stopped and continued within the same millisecond.
    db.start_task("A", 1_500).unwrap();
    assert_eq!(names(&db)[0].1, [(1_000, None)]);
    assert_eq!(db.tasks().unwrap()[0].spans(1_700), [(1_000, 1_700)]);

    let mut task = db.tasks().unwrap().remove(0);
    task.periods = vec![
        (0, Some(10)),
        (5, Some(8)),
        (8, Some(20)),
        (20, Some(30)),
        (40, None),
    ];
    assert_eq!(task.running_since(), Some(40));
    assert_eq!(task.spans(50), [(0, 30), (40, 50)]);
    assert_eq!(task.spans(40), [(0, 30)]);
}

#[test]
fn a_task_counts_only_what_was_recorded_in_its_periods() {
    let (source, scope, host) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
    let mut db = Store::in_memory().unwrap();
    db.register_source(&SourceRegistration {
        id: source,
        scope,
        host,
        provider: Provider::Codex,
        scope_kind: ScopeKind::UnknownIsolated,
        kind: SourceKind::Log,
        coverage: Coverage::RequestEvents,
        consented_at_ms: 0,
        adapter_version: 1,
    })
    .unwrap();
    // Each event is a different power of two, so a sum shows which ones it has.
    let times = [
        Some(99),
        Some(100),
        Some(199),
        Some(200),
        Some(300),
        Some(399),
        Some(400),
        None,
    ];
    let observations = (0u8..).zip(times).map(|(n, at)| UsageObservation {
        identity: SourceIdentity::Native([n; 32]),
        logical_alias: None,
        coverage: Overlap::Authoritative,
        kind: EventKind::Request,
        outcome: Outcome::Complete,
        record_end_offset: i64::from(n) + 1,
        model: None,
        project: None,
        event_at_ms: at,
        observed_at_ms: 1,
        reported: ReportedUsage {
            input: Some(0),
            output: Some(1 << n),
            ..Default::default()
        },
        semantics: UsageSemantics::CodexV1,
        durations: Default::default(),
    });
    db.ingest(&IngestBatch {
        source,
        stream: [9; 32],
        expected_version: 0,
        next: StreamCheckpoint {
            committed_offset: 100,
            parser_version: 1,
            ..Default::default()
        },
        committed_at_ms: 1,
        observations: observations.collect(),
    })
    .unwrap();
    let output = |periods: &[(i64, i64)]| {
        let groups = db.usage_in_periods(scope, host, periods, &[]).unwrap();
        assert!(groups.len() <= 1 && groups.iter().all(|g| g.bucket == Some(0)));
        groups.first().map(|g| g.summary.output.known_sum.unwrap())
    };
    assert_eq!(output(&[(100, 200)]), Some(2 + 4));
    assert_eq!(output(&[(100, 200), (300, 400)]), Some(2 + 4 + 16 + 32));
    // Each period can have its own bucket, and two of them can share one.
    let ranges = [((99, 100), 7), ((100, 200), 3), ((200, 400), 7)];
    let groups = db.usage_in_ranges(scope, host, &ranges, &[]).unwrap();
    let sums: Vec<_> = (groups.iter())
        .map(|g| (g.bucket, g.summary.output.known_sum))
        .collect();
    assert_eq!(
        sums,
        [(Some(3), Some(2 + 4)), (Some(7), Some(1 + 8 + 16 + 32))]
    );
    // Periods that touch count nothing twice.
    assert_eq!(output(&[(100, 199), (199, 201)]), Some(2 + 4 + 8));
    assert_eq!(output(&[(500, 600)]), None);
    assert_eq!(output(&[]), None);
    for bad in [
        &[(5, 5)][..],
        &[(5, 4)],
        &[(0, 10), (9, 20)],
        &[(10, 20), (0, 5)],
    ] {
        let refused = db.usage_in_periods(scope, host, bad, &[]);
        assert_eq!(refused, Err(StoreError::Invalid));
        assert_eq!(db.energy_in_periods(host, bad), Err(StoreError::Invalid));
    }
}
