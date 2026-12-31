//! Every reply here is invented. The server is this test program, started again.
use std::io::{BufRead, Write};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokenmeter_codex::limits::{CodexSearch, LimitWindow, LimitsError, app_server, parse, read};

const MODE: &str = "TM_SYNTHETIC_CODEX";
const LONG: Duration = Duration::from_secs(20);

fn synthetic_reply() -> Value {
    let limit = |id: &str, name: Value, primary: Value, secondary: Value| {
        json!({"limitId": id, "limitName": name, "primary": primary, "secondary": secondary,
            "credits": {"hasCredits": true, "unlimited": false, "balance": "PRIVATE_CANARY"},
            "planType": "PRIVATE_CANARY", "rateLimitReachedType": null})
    };
    let window = |used: Value, minutes: i64, reset: i64| json!({"usedPercent": used, "windowDurationMins": minutes, "resetsAt": reset});
    let codex = limit(
        "codex",
        Value::Null,
        window(json!(25), 300, 1_800_000_000),
        window(json!(63.5), 10_080, 1_800_500_000),
    );
    let other = limit(
        "codex_other",
        json!("Synthetic limit"),
        window(json!(0), 60, 1_800_000_060),
        Value::Null,
    );
    json!({"rateLimits": codex, "rateLimitsByLimitId": {"codex_other": other, "codex": codex},
        "accountId": "PRIVATE_CANARY", "ordinaryUsageAllowed": true, "somethingNew": [1]})
}

/// Not a test. `server` starts this program again to play the App Server.
#[test]
#[ignore = "plays the server for the other tests"]
fn synthetic_server() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    let mut output = std::io::stdout().lock();
    let mut say = |value: Value| {
        writeln!(output, "{value}").unwrap();
        output.flush().unwrap();
    };
    say(Value::Null);
    let mut methods = Vec::new();
    for line in std::io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let method = request["method"].as_str().unwrap().to_owned();
        methods.push(method.clone());
        match (mode.as_str(), method.as_str()) {
            ("silent", _) => {}
            ("quits", _) => return,
            (_, "initialize") => {
                assert_eq!(request["params"]["clientInfo"]["name"], "tokenmeter");
                say(json!({"id": 0, "result": {"userAgent": "synthetic"}}));
            }
            (_, "initialized") => {}
            ("signed out", _) => {
                say(json!({"id": 1, "error": {"code": -32600, "message": "PRIVATE_CANARY"}}))
            }
            ("offline", _) => {
                say(json!({"id": 1, "error": {"code": -32603, "message": "PRIVATE_CANARY"}}))
            }
            (_, "account/rateLimits/read") => {
                assert_eq!(methods, ["initialize", "initialized", method.as_str()]);
                assert_eq!(request.get("params"), None);
                // Neither of these is the answer.
                say(json!({"method": "account/updated", "params": {"authMode": null}}));
                say(json!({"id": 1, "method": "synthetic/request", "params": {}}));
                say(json!({"id": 1, "result": synthetic_reply()}));
            }
            (_, other) => panic!("unexpected request {other}"),
        }
    }
    if mode == "stays" {
        std::thread::sleep(LONG);
    }
}

fn server(mode: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["synthetic_server", "--exact", "--ignored", "--nocapture"])
        .env(MODE, mode);
    command
}

fn ask(mode: &str, timeout: Duration) -> Result<Vec<LimitWindow>, LimitsError> {
    read(server(mode), timeout, &AtomicBool::new(false))
}

#[test]
fn every_window_is_read_and_nothing_personal_is_kept() {
    let windows = ask("answers", LONG).unwrap();
    let short: Vec<_> = windows
        .iter()
        .map(|w| {
            (
                w.limit.as_str(),
                w.name.as_deref(),
                w.used_scale4,
                w.duration_mins,
                w.resets_at_ms,
            )
        })
        .collect();
    assert_eq!(
        short,
        [
            ("codex", None, 250_000, Some(300), Some(1_800_000_000_000)),
            (
                "codex",
                None,
                635_000,
                Some(10_080),
                Some(1_800_500_000_000)
            ),
            (
                "codex_other",
                Some("Synthetic limit"),
                0,
                Some(60),
                Some(1_800_000_060_000)
            ),
        ]
    );
    assert!(!format!("{windows:?}").contains("PRIVATE_CANARY"));
}

#[test]
fn failures_stay_apart_and_carry_no_text() {
    assert_eq!(ask("signed out", LONG), Err(LimitsError::Unsupported));
    assert_eq!(ask("offline", LONG), Err(LimitsError::Failed));
    assert_eq!(ask("quits", LONG), Err(LimitsError::Failed));
    let missing = Command::new(std::env::temp_dir().join("tokenmeter-no-such-program"));
    let missing = read(missing, LONG, &AtomicBool::new(false));
    assert_eq!(missing, Err(LimitsError::Failed));
}

/// Needs no account and uses no allowance: Codex gets an empty folder of its own.
#[test]
#[ignore = "starts the Codex that is installed on this computer, signed out"]
fn the_installed_codex_understands_the_request() {
    let home = std::env::temp_dir().join(format!("tm-codex-home-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&home).unwrap();
    let program = CodexSearch::from_environment(None).find();
    let mut command = app_server(&program.expect("Codex is not installed"), &home);
    command
        .env("CODEX_HOME", &home)
        .env_remove("OPENAI_API_KEY")
        .env_remove("CODEX_API_KEY");
    let answer = read(command, LONG, &AtomicBool::new(false));
    // Codex may still be closing its files.
    let removed = (0..50).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        std::fs::remove_dir_all(&home).is_ok()
    });
    assert!(removed);
    assert_eq!(answer, Err(LimitsError::Unsupported));
}

#[test]
fn a_silent_or_lingering_server_is_ended() {
    let start = Instant::now();
    assert_eq!(
        ask("silent", Duration::from_millis(600)),
        Err(LimitsError::TimedOut)
    );
    let cancel = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let reading = scope.spawn(|| read(server("silent"), LONG, &cancel));
        std::thread::sleep(Duration::from_millis(200));
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(reading.join().unwrap(), Err(LimitsError::Cancelled));
    });
    // The answer still counts when the server does not end by itself.
    assert_eq!(ask("stays", LONG).unwrap().len(), 3);
    assert!(start.elapsed() < Duration::from_secs(15));
}

#[test]
fn older_replies_have_one_limit_and_bad_values_are_refused() {
    let window =
        |used: Value| json!({"usedPercent": used, "windowDurationMins": null, "resetsAt": null});
    let old = |used: Value| json!({"rateLimits": {"primary": window(used)}}).to_string();
    let read = parse(&old(json!(7))).unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!(
        (read[0].limit.as_str(), read[0].used_scale4),
        ("codex", 70_000)
    );
    assert_eq!((read[0].duration_mins, read[0].resets_at_ms), (None, None));
    // An account without rolling windows is not an error, and not zero percent.
    let none = json!({"rateLimits": {"primary": null}, "rateLimitsByLimitId": {}});
    assert_eq!(parse(&none.to_string()), Ok(vec![]));

    for bad in [json!(-1), json!("7"), json!(null), json!(1e9)] {
        assert_eq!(parse(&old(bad)), Err(LimitsError::Format));
    }
    let with = |field: &str, value: Value| {
        let mut window = window(json!(7));
        window[field] = value;
        parse(&json!({"rateLimits": {"primary": window}}).to_string())
    };
    assert_eq!(
        with("windowDurationMins", json!(0)),
        Err(LimitsError::Format)
    );
    assert_eq!(with("resetsAt", json!(-5)), Err(LimitsError::Format));
    assert_eq!(with("resetsAt", json!(i64::MAX)), Err(LimitsError::Format));
    let named = |id: &str| {
        parse(
            &json!({"rateLimits": {}, "rateLimitsByLimitId": {id: {"primary": window(json!(1))}}})
                .to_string(),
        )
    };
    assert!(named("codex").is_ok());
    assert_eq!(named("a\nb"), Err(LimitsError::Format));
    assert_eq!(named(&"x".repeat(65)), Err(LimitsError::Format));
    for bad in ["", "null", "[]", "{}"] {
        assert_eq!(parse(bad), Err(LimitsError::Format));
    }
}

#[test]
fn the_program_is_found_only_in_absolute_folders() {
    let root = std::env::temp_dir().join(format!("tm-codex-find-{}", uuid::Uuid::new_v4()));
    let name = if cfg!(windows) { "codex.exe" } else { "codex" };
    for folder in ["first", "versions/old", "versions/new"] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
        std::fs::write(root.join(folder).join(name), "").unwrap();
        // The newer version needs a later file time.
        std::thread::sleep(Duration::from_millis(30));
    }
    let mut search = CodexSearch {
        folders: vec![
            "".into(),
            ".".into(),
            root.join("absent"),
            root.join("first"),
        ],
        versions: Some(root.join("versions")),
    };
    assert_eq!(search.find(), Some(root.join("first").join(name)));
    search.folders.pop();
    assert_eq!(search.find(), Some(root.join("versions/new").join(name)));
    assert_eq!(CodexSearch::default().find(), None);
    let command = app_server(&root.join(name), &root);
    assert_eq!(command.get_args().collect::<Vec<_>>(), ["app-server"]);
    assert_eq!(command.get_current_dir(), Some(root.as_path()));
    std::fs::remove_dir_all(root).unwrap();
}
