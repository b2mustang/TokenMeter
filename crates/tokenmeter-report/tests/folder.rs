//! Reports in a synthetic shared folder, including files that nobody should trust.
use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};
use tokenmeter_report::*;
use uuid::Uuid;

struct Shared(PathBuf);

impl Shared {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("tm-report-{}", Uuid::new_v4()));
        fs::create_dir(&folder).unwrap();
        Self(folder)
    }

    fn files(&self) -> Vec<String> {
        let entries = fs::read_dir(&self.0).unwrap().flatten();
        entries
            .map(|e| e.file_name().into_string().unwrap())
            .collect()
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const DAY_MS: i64 = 86_400_000;

fn day(n: i64) -> Day {
    Day::of(n * DAY_MS).unwrap()
}

fn row(n: i64, model: &str, output: u64) -> Row {
    Row {
        day: day(n),
        source: Source::ClaudeHistory,
        model: Some(model.into()),
        task: None,
        counts: Counts {
            requests: 1,
            output: Count {
                known: Some(output),
                unknown_requests: 0,
            },
            ..Default::default()
        },
    }
}

fn report(id: u128, name: &str, at: i64, rows: Vec<Row>) -> Report {
    Report::new(Uuid::from_u128(id), name.into(), at, rows).unwrap()
}

#[test]
fn days_are_in_utc_and_written_in_full() {
    assert_eq!(day(0).to_string(), "1970-01-01");
    assert_eq!(Day::of(-1).unwrap().to_string(), "1969-12-31");
    assert_eq!(Day::of(DAY_MS - 1), Some(day(0)));
    assert_eq!(Day::of(i64::MAX), None);
    let parse = |text: &str| serde_json::from_value::<Day>(json!(text)).ok();
    assert_eq!(parse("1970-01-02"), Some(day(1)));
    for bad in [
        "1970-1-2",
        "1970-02-30",
        "1970-13-01",
        "+970-01-01",
        "1970-01-01T",
        "1970/01/01",
        "197é-01-01",
        "",
    ] {
        assert_eq!(parse(bad), None, "{bad}");
    }
}

#[test]
fn a_new_report_replaces_the_old_one_and_people_are_added_up() {
    let shared = Shared::new();
    let write = |report: Report| report.write(&shared.0).unwrap();
    write(report(1, "Dana Example", 10, vec![row(1, "a", 1)]));
    // The same computer again, with everything it reported before.
    write(report(
        1,
        "Dana Example",
        20,
        vec![row(1, "a", 1), row(2, "a", 2)],
    ));
    // Their second computer, with other capital letters.
    write(report(2, "dana example", 15, vec![row(2, "a", 4)]));
    write(report(3, "Alex Example", 5, vec![row(0, "a", 8)]));
    assert_eq!(shared.files().len(), 3);

    let folder = read_folder(&shared.0, day(1)).unwrap();
    assert_eq!(folder.unreadable, 0);
    let [alex, dana] = &folder.people[..] else {
        panic!("two people")
    };
    // Nothing in this period, but the person did report.
    assert_eq!((alex.name.as_str(), alex.rows.len()), ("Alex Example", 0));
    assert_eq!((dana.computers, dana.reported_at_ms), (2, 20));
    let days: Vec<_> = (dana.rows.iter())
        .map(|r| (r.day, r.counts.requests, r.counts.output.known.unwrap()))
        .collect();
    assert_eq!(days, [(day(1), 1, 1), (day(2), 2, 6)]);
    let all = merge(dana.rows.clone(), |row| row.model.clone());
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].counts.output.known, Some(7));
}

#[test]
fn unknown_counts_stay_unknown_in_a_sum() {
    let known = Count {
        known: Some(5),
        unknown_requests: 0,
    };
    let unknown = Count {
        known: None,
        unknown_requests: 1,
    };
    let cost = |nano_usd, unpriced| Cost {
        nano_usd,
        unpriced,
        ..Default::default()
    };
    let mut sum = Counts {
        input: unknown,
        output: known,
        list_cost: Some(cost(None, 1)),
        ..Default::default()
    };
    sum.add(&Counts {
        input: unknown,
        output: unknown,
        list_cost: Some(cost(Some(3), 0)),
        ..Default::default()
    });
    assert_eq!((sum.input.known, sum.input.unknown_requests), (None, 2));
    assert_eq!(
        (sum.output.known, sum.output.unknown_requests),
        (Some(5), 1)
    );
    assert_eq!(sum.list_cost, Some(cost(Some(3), 1)));
    let mut local = Counts::default();
    local.add(&Counts::default());
    assert_eq!(local.list_cost, None);
}

#[test]
fn only_the_newest_rows_are_kept_and_names_are_checked() {
    let rows = (0..MAX_ROWS as i64 + 5).map(|n| row(n, "a", 1)).collect();
    let kept = report(1, "Dana", 0, rows).rows;
    assert_eq!(kept.len(), MAX_ROWS);
    assert_eq!((kept[0].day, kept[1].day), (day(5), day(6)));
    let new = |name: &str| Report::new(Uuid::nil(), name.into(), 0, vec![]);
    assert!(new(&"é".repeat(LONGEST_NAME)).is_some());
    for bad in ["", " Dana", "Dana\n", &"x".repeat(LONGEST_NAME + 1)] {
        assert!(new(bad).is_none(), "{bad}");
    }
    for bad in ["C:\\secret", "../up", "a b", ""] {
        assert!(Report::new(Uuid::nil(), "Dana".into(), 0, vec![row(1, bad, 1)]).is_none());
    }
}

#[test]
fn a_damaged_or_forged_file_never_spoils_the_others() {
    let shared = Shared::new();
    let good = report(1, "Dana", 1, vec![row(1, "a", 1)]);
    good.write(&shared.0).unwrap();
    let valid = serde_json::to_value(&good).unwrap();
    let mut id = 100u128;
    let mut put = |bytes: &[u8]| {
        id += 1;
        let name = format!("tokenmeter-report-{}.json", Uuid::from_u128(id));
        fs::write(shared.0.join(name), bytes).unwrap();
        Uuid::from_u128(id)
    };
    // Each change alone makes the file invalid, although its name matches.
    let changes: [(&str, Value); 13] = [
        ("/format", json!("other")),
        ("/version", json!(2)),
        ("/name", json!("two\nlines")),
        ("/reportedAtMs", json!(-1)),
        ("/reportedAtMs", json!(8_640_000_000_000_001_i64)),
        ("/rows/0/day", json!("1970-02-31")),
        ("/rows/0/source", json!("other")),
        ("/rows/0/model", json!("<b>")),
        ("/rows/0/task", json!("")),
        ("/rows/0/counts/requests", json!(-1)),
        ("/rows/0/counts/output/known", json!(1_u64 << 53)),
        ("/rows/0/counts/output/known", json!(1.5)),
        ("/rows/0/counts/listCost", json!({"prompt": "x"})),
    ];
    let mut bad = 0;
    for (path, value) in changes {
        let id = put(b"");
        let mut forged = valid.clone();
        forged["id"] = json!(id);
        *forged.pointer_mut(path).unwrap() = value;
        let name = format!("tokenmeter-report-{id}.json");
        fs::write(shared.0.join(name), forged.to_string()).unwrap();
        bad += 1;
    }
    // A copy under another number, an unknown field, no JSON, and too much.
    put(valid.to_string().as_bytes());
    let mut extra = valid.clone();
    extra["prompt"] = json!("x");
    put(extra.to_string().as_bytes());
    put(b"\xff\x00");
    let mut large = valid.clone();
    large["id"] = json!(put(b""));
    // Valid but for its size, because JSON allows any number of spaces.
    let place = format!("tokenmeter-report-{}.json", large["id"].as_str().unwrap());
    let mut padded = large.to_string().into_bytes();
    padded.resize(MAX_BYTES as usize + 1, b' ');
    fs::write(shared.0.join(place), padded).unwrap();
    bad += 4;
    let directory = format!("tokenmeter-report-{}.json", Uuid::from_u128(99));
    fs::create_dir(shared.0.join(directory)).unwrap();
    bad += 1;
    // Not reports at all, and copies that a synchronized folder makes.
    let number = Uuid::from_u128(1);
    for name in [
        "notes.txt".to_owned(),
        format!("tokenmeter-report-{number} (1).json"),
        format!("tokenmeter-report-{number}-PC.json"),
        format!("tokenmeter-report-{}.json", number.simple()),
        format!("tokenmeter-report-{number}.x.new"),
    ] {
        fs::write(shared.0.join(name), valid.to_string()).unwrap();
    }
    let folder = read_folder(&shared.0, day(0)).unwrap();
    assert_eq!(folder.unreadable, bad);
    assert_eq!(folder.people.len(), 1);
    assert_eq!(folder.people[0].rows, good.rows);
}

#[test]
fn a_failed_write_leaves_the_folder_as_it_was() {
    let shared = Shared::new();
    let good = report(1, "Dana", 1, vec![]);
    assert!(good.write(&shared.0.join("missing")).is_err());
    // Something else has the place of the report, so it cannot be replaced.
    let taken = format!("tokenmeter-report-{}.json", good.id);
    fs::create_dir_all(shared.0.join(&taken).join("inside")).unwrap();
    assert!(good.write(&shared.0).is_err());
    assert_eq!(shared.files(), [taken]);
    assert!(read_folder(&shared.0.join("missing"), day(0)).is_err());
}

#[cfg(unix)]
#[test]
fn links_are_neither_read_nor_written_through() {
    let shared = Shared::new();
    let own = shared.0.join("private.txt");
    let good = report(1, "Dana", 1, vec![]);
    fs::write(&own, serde_json::to_string(&good).unwrap()).unwrap();
    let place = shared.0.join(format!("tokenmeter-report-{}.json", good.id));
    std::os::unix::fs::symlink(&own, &place).unwrap();
    let folder = read_folder(&shared.0, day(0)).unwrap();
    assert_eq!((folder.people.len(), folder.unreadable), (0, 1));
    report(1, "Dana", 2, vec![]).write(&shared.0).unwrap();
    assert!(!fs::symlink_metadata(&place).unwrap().is_symlink());
    assert!(
        fs::read_to_string(&own)
            .unwrap()
            .contains("\"reportedAtMs\":1")
    );
}

#[test]
fn the_documented_example_is_a_valid_report() {
    let page = include_str!("../../../docs/COMPANY_REPORTS.md");
    let example = page.split("```json").nth(1).unwrap();
    let example = example.split("```").next().unwrap();
    let report = Report::parse(example.as_bytes()).unwrap();
    assert_eq!(report.name, "Dana Example");
    // Nothing is missing from it either.
    let written = serde_json::to_value(&report).unwrap();
    assert_eq!(written, serde_json::from_str::<Value>(example).unwrap());
}
