//! The whole service against synthetic logs, a synthetic runtime and an
//! in-memory credential store. No real tool folder, account or key is used.
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ruzstd::encoding::{CompressionLevel, compress_to_vec};
use serde_json::{Value, json};
use tokenmeter_core::storage::{
    Coverage, Provider, ScopeKind, SourceKind, SourceRegistration, Store,
};
use tokenmeter_remote::Fingerprint;
use tokenmeter_server::{Data, Server};
use tokenmeter_service::*;
use uuid::Uuid;

const ALL_TIME: [i64; 2] = [0, i64::MAX];
/// Stands in for everything that must never be stored.
const CANARY: &str = "PRIVATE-CANARY";

#[derive(Default)]
struct FakeSecrets {
    entries: Mutex<HashMap<String, String>>,
    unavailable: AtomicBool,
}

impl FakeSecrets {
    fn check(&self) -> Result<(), SecretUnavailable> {
        match self.unavailable.load(Ordering::SeqCst) {
            true => Err(SecretUnavailable),
            false => Ok(()),
        }
    }
}

impl SecretStore for FakeSecrets {
    fn read(&self, name: &str) -> Result<Option<String>, SecretUnavailable> {
        self.check()?;
        Ok(self.entries.lock().unwrap().get(name).cloned())
    }
    fn write(&self, name: &str, value: &str) -> Result<(), SecretUnavailable> {
        self.check()?;
        let mut entries = self.entries.lock().unwrap();
        entries.insert(name.into(), value.into());
        Ok(())
    }
    fn remove(&self, name: &str) -> Result<(), SecretUnavailable> {
        self.check()?;
        self.entries.lock().unwrap().remove(name);
        Ok(())
    }
}

struct Rig {
    root: PathBuf,
    config: Config,
    secrets: Arc<FakeSecrets>,
}

impl Rig {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("tm-service-{}", Uuid::new_v4()));
        for folder in ["claude/projects/p", "codex/sessions/2026/01", "exports"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        Self {
            config: Config {
                data_dir: root.join("data"),
                claude_home: Some(root.join("claude")),
                codex_home: Some(root.join("codex")),
                // Closed ports: a test never reaches a real runtime.
                ollama_port: 1,
                lm_studio_port: 1,
                quota_helper: Some(root.join("tokenmeter-claude")),
                codex: CodexSearch {
                    folders: vec![root.join("bin")],
                    versions: None,
                },
                export_dir: Some(root.join("exports")),
            },
            root,
            secrets: Arc::default(),
        }
    }

    fn start(&self) -> Service {
        Service::start(self.config.clone(), self.secrets.clone())
    }

    fn claude(&self) -> PathBuf {
        self.root.join("claude/projects/p/one.jsonl")
    }

    fn codex(&self) -> PathBuf {
        self.root.join("codex/sessions/2026/01/rollout-one.jsonl")
    }

    /// Every byte TokenMeter wrote, including the write-ahead log.
    fn written(&self) -> String {
        fn collect(directory: &Path, out: &mut String) {
            for entry in fs::read_dir(directory).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect(&path, out);
                } else if let Ok(bytes) = fs::read(&path) {
                    out.push_str(&String::from_utf8_lossy(&bytes));
                }
            }
        }
        let mut out = String::new();
        collect(&self.config.data_dir, &mut out);
        collect(&self.root.join("exports"), &mut out);
        out
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn append(path: &Path, values: &[Value]) {
    let mut options = fs::OpenOptions::new();
    let mut file = options.create(true).append(true).open(path).unwrap();
    for value in values {
        writeln!(file, "{value}").unwrap();
    }
}

fn claude_line(id: &str, output: i64) -> Value {
    json!({"type":"assistant","version":"9.8.7","timestamp":"2026-01-02T00:00:04Z","cwd":CANARY,
        "message":{"id":id,"role":"assistant","stop_reason":"end_turn","model":"synthetic-claude",
        "content":[{"type":"text","text":CANARY}],
        "usage":{"input_tokens":100,"cache_read_input_tokens":60,"cache_creation_input_tokens":40,
        "cache_creation":{"ephemeral_5m_input_tokens":30,"ephemeral_1h_input_tokens":10},
        "output_tokens":output}}})
}

fn codex_line(id: &str) -> Value {
    let usage = json!({"input_tokens":100,"cached_input_tokens":20,"cache_write_input_tokens":0,
        "output_tokens":30,"reasoning_output_tokens":10,"total_tokens":130});
    json!({"timestamp":"2026-01-02T00:00:04.000Z","ordinal":7,"type":"token_usage_record","payload":{
        "thread_id":CANARY,"turn_id":"t","session_id":"s","root_turn_id":"r",
        "response_id":id,"model":"synthetic-codex","usage":usage,
        "turn_token_usage":usage,"thread_token_usage":usage}})
}

fn source(service: &Service, name: SourceName) -> SourceView {
    let mut sources = service.overview().sources.into_iter();
    sources.find(|s| s.name == name).unwrap()
}

fn requests(service: &Service, name: SourceName) -> usize {
    let usage = service.usage(&ALL_TIME).unwrap();
    let rows = usage.rows.iter().filter(|r| r.source == name);
    rows.map(|r| r.requests).sum()
}

#[test]
fn the_window_gets_answers_during_a_long_import() {
    let rig = Rig::new();
    for file in 0..200 {
        let path = rig.root.join(format!("claude/projects/p/{file}.jsonl"));
        append(&path, &[claude_line(&format!("msg_{file}"), 5)]);
    }
    let service = rig.start();
    service
        .set_enabled(SourceName::ClaudeHistory, true)
        .unwrap();
    // The stages that a window would show. Nearly every file is one, unless the
    // collector keeps the window waiting.
    let mut stages = std::collections::BTreeSet::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let view = source(&service, SourceName::ClaudeHistory);
        stages.insert(view.files_remaining);
        if view.state == SourceState::Active {
            break;
        }
        assert!(Instant::now() < deadline, "timed out: {stages:?}");
    }
    assert_eq!(requests(&service, SourceName::ClaudeHistory), 200);
    assert!(stages.len() > 100, "{stages:?}");
}

#[test]
fn nothing_is_written_before_the_first_opt_in() {
    let rig = Rig::new();
    append(&rig.claude(), &[claude_line("msg_a", 5)]);
    let service = rig.start();
    service.refresh();
    let overview = service.overview();
    assert_eq!(overview.problem, None);
    assert_eq!(overview.sources.len(), 7);
    assert!(overview.sources.iter().all(|s| s.state == SourceState::Off));
    assert!(service.usage(&ALL_TIME).unwrap().rows.is_empty());
    assert!(service.energy(&ALL_TIME).unwrap().is_empty());
    assert!(service.rates().unwrap().is_empty());
    assert_eq!(service.delete_history(SourceName::ClaudeHistory), Ok(0));
    drop(service);
    assert!(!rig.config.data_dir.exists());
    assert!(rig.secrets.entries.lock().unwrap().is_empty());
}

#[test]
fn logs_are_imported_once_across_appends_restarts_moves_and_replacement() {
    let rig = Rig::new();
    let (claude, codex) = (SourceName::ClaudeHistory, SourceName::CodexHistory);
    append(&rig.claude(), &[claude_line("msg_a", 5)]);
    append(&rig.codex(), &[codex_line("resp_a"), codex_line("resp_b")]);

    let service = rig.start();
    service.set_enabled(claude, true).unwrap();
    // Consent for one tool does not cover another.
    wait_for("Claude import", || requests(&service, claude) == 1);
    assert_eq!(requests(&service, codex), 0);
    service.set_enabled(codex, true).unwrap();
    wait_for("Codex import", || requests(&service, codex) == 2);
    wait_for("both idle", || {
        [claude, codex].map(|n| source(&service, n).state) == [SourceState::Active; 2]
    });
    let usage = service.usage(&ALL_TIME).unwrap();
    let row = usage.rows.iter().find(|r| r.source == claude).unwrap();
    assert_eq!(row.model.as_deref(), Some("synthetic-claude"));
    assert_eq!(row.output.known.as_deref(), Some("5"));
    assert_eq!(row.input.known.as_deref(), Some("200"));

    append(&rig.claude(), &[claude_line("msg_b", 6)]);
    service.refresh();
    wait_for("appended line", || requests(&service, claude) == 2);
    drop(service);

    // Codex archives the session: the same file under another folder.
    let archive = rig.root.join("codex/archived_sessions");
    fs::create_dir_all(&archive).unwrap();
    fs::rename(rig.codex(), archive.join("rollout-one.jsonl")).unwrap();
    // The Claude file is replaced by a shorter one with one new record.
    fs::write(rig.claude(), "").unwrap();
    append(&rig.claude(), &[claude_line("msg_c", 7)]);
    let service = rig.start();
    wait_for("replaced file", || requests(&service, claude) == 3);
    wait_for("idle", || {
        source(&service, codex).state == SourceState::Active
    });
    assert_eq!(requests(&service, codex), 2);
    drop(service);
    assert!(!rig.written().contains(CANARY));
}

/// Replace a session by its compressed form, as Codex does.
fn compress(path: &Path) -> PathBuf {
    let archive = PathBuf::from(format!("{}.zst", path.display()));
    let text = fs::read(path).unwrap();
    let packed = compress_to_vec(text.as_slice(), CompressionLevel::Fastest);
    fs::write(&archive, packed).unwrap();
    fs::remove_file(path).unwrap();
    archive
}

#[test]
fn a_session_stays_the_same_when_codex_compresses_and_continues_it() {
    let rig = Rig::new();
    let codex = SourceName::CodexHistory;
    let settled = |service: &Service, expected| {
        service.refresh();
        wait_for("the import", || requests(service, codex) == expected);
        wait_for("idle", || {
            source(service, codex).state == SourceState::Active
        });
    };
    // Longer than one batch, so that the archive has to stay open.
    let folder = rig.root.join("codex/sessions/2026/01");
    let old: Vec<_> = (0..2_500)
        .map(|n| codex_line(&format!("resp_old_{n}")))
        .collect();
    append(&folder.join("rollout-old.jsonl"), &old);
    let old = compress(&folder.join("rollout-old.jsonl"));
    append(&rig.codex(), &[codex_line("resp_a")]);
    let service = rig.start();
    service.set_enabled(codex, true).unwrap();
    settled(&service, 2_501);
    drop(service);

    // Compressed after a line that TokenMeter has not seen yet.
    append(&rig.codex(), &[codex_line("resp_b")]);
    let archive = compress(&rig.codex());
    // This one was read to its end. It is not opened again after a restart.
    let length = fs::metadata(&old).unwrap().len() as usize;
    fs::write(&old, vec![b'x'; length]).unwrap();
    let service = rig.start();
    settled(&service, 2_502);
    assert_eq!(source(&service, codex).files_failed, 0);

    // Continued: the plain file is back with one more line. For a moment both
    // exist, and a damaged archive then does not matter.
    append(
        &rig.codex(),
        &["resp_a", "resp_b", "resp_c"].map(codex_line),
    );
    fs::write(&archive, b"synthetic").unwrap();
    settled(&service, 2_503);
    assert_eq!(source(&service, codex).files_failed, 0);
    fs::remove_file(rig.codex()).unwrap();
    service.refresh();
    let failed = |count| source(&service, codex).files_failed == count;
    wait_for("the damaged file", || failed(1));
    // Still shown after the next scan, although it is not tried again.
    let scanned = source(&service, codex).last_success_ms;
    std::thread::sleep(Duration::from_millis(5));
    service.refresh();
    wait_for("a scan", || {
        source(&service, codex).last_success_ms > scanned
    });
    assert!(failed(1));
    fs::remove_file(&archive).unwrap();
    service.refresh();
    wait_for("its removal", || failed(0));
    assert_eq!(requests(&service, codex), 2_503);
    drop(service);
    assert!(!rig.written().contains(CANARY));
}

#[test]
fn a_long_session_without_usage_per_response_is_a_gap() {
    let rig = Rig::new();
    let line = json!({"timestamp":"2026-01-02T00:00:04.000Z","type":"event_msg","payload":{
        "type":"token_count","info":{"total_token_usage":{"input_tokens":1}}}});
    append(&rig.codex(), &vec![line; 2_500]);
    let service = rig.start();
    service.set_enabled(SourceName::CodexHistory, true).unwrap();
    wait_for("the gap", || {
        source(&service, SourceName::CodexHistory).files_without_usage == 1
    });
    assert_eq!(requests(&service, SourceName::CodexHistory), 0);
}

#[test]
fn a_missing_folder_and_an_unreadable_line_are_reported() {
    let mut rig = Rig::new();
    rig.config.claude_home = Some(rig.root.join("absent"));
    let mut bad = codex_line("resp_a");
    bad["payload"]["usage"]["input_tokens"] = json!(-1);
    append(&rig.codex(), &[bad, codex_line("resp_b")]);
    let service = rig.start();
    service
        .set_enabled(SourceName::ClaudeHistory, true)
        .unwrap();
    service.set_enabled(SourceName::CodexHistory, true).unwrap();
    wait_for("missing folder", || {
        source(&service, SourceName::ClaudeHistory).state == SourceState::FolderMissing
    });
    wait_for("import", || {
        requests(&service, SourceName::CodexHistory) == 1
    });
    let rejected = |s: &Service| source(s, SourceName::CodexHistory).lines_rejected;
    assert_eq!(rejected(&service), 1);
    drop(service);
    // The line is not read again, so its count must survive a restart.
    assert_eq!(rejected(&rig.start()), 1);
}

#[test]
fn without_a_credential_store_nothing_is_collected_or_written() {
    let rig = Rig::new();
    append(&rig.claude(), &[claude_line("msg_a", 5)]);
    rig.secrets.unavailable.store(true, Ordering::SeqCst);
    let service = rig.start();
    for name in [SourceName::ClaudeHistory, SourceName::Ollama] {
        assert_eq!(
            service.set_enabled(name, true),
            Err(ServiceError::SecretStore)
        );
    }
    assert!(!rig.config.data_dir.exists());
    // It works once the user has fixed the store, without a restart.
    rig.secrets.unavailable.store(false, Ordering::SeqCst);
    service
        .set_enabled(SourceName::ClaudeHistory, true)
        .unwrap();
    wait_for("import", || {
        requests(&service, SourceName::ClaudeHistory) == 1
    });
}

#[test]
fn a_locked_or_lost_key_stops_collection_and_keeps_history_readable() {
    let rig = Rig::new();
    let name = SourceName::ClaudeHistory;
    append(&rig.claude(), &[claude_line("msg_a", 5)]);
    let service = rig.start();
    service.set_enabled(name, true).unwrap();
    wait_for("import", || requests(&service, name) == 1);
    drop(service);

    rig.secrets.unavailable.store(true, Ordering::SeqCst);
    append(&rig.claude(), &[claude_line("msg_b", 5)]);
    let service = rig.start();
    assert_eq!(service.overview().problem, Some(ServiceError::SecretStore));
    assert_eq!(source(&service, name).state, SourceState::Error);
    service.refresh();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(requests(&service, name), 1);
    assert!(service.export(ExportFormat::Csv, &ALL_TIME).is_ok());
    // Unlocking and refreshing is enough to continue.
    rig.secrets.unavailable.store(false, Ordering::SeqCst);
    service.refresh();
    wait_for("import", || requests(&service, name) == 2);
    drop(service);

    // A lost key is reported and never silently replaced.
    let kept = std::mem::take(&mut *rig.secrets.entries.lock().unwrap());
    assert_eq!(kept.len(), 1);
    let service = rig.start();
    assert_eq!(service.overview().problem, Some(ServiceError::SecretStore));
    let refused = service.set_enabled(SourceName::CodexHistory, true);
    assert_eq!(refused, Err(ServiceError::SecretStore));
    assert!(rig.secrets.entries.lock().unwrap().is_empty());
    // Consent can still be withdrawn, and history can still be deleted.
    service.set_enabled(name, false).unwrap();
    assert_eq!(service.delete_history(name), Ok(2));
}

#[test]
fn a_damaged_profile_or_a_second_copy_is_refused() {
    let rig = Rig::new();
    let service = rig.start();
    service
        .set_enabled(SourceName::ClaudeHistory, true)
        .unwrap();
    let second = rig.start();
    assert_eq!(second.overview().problem, Some(ServiceError::InUse));
    assert_eq!(second.usage(&ALL_TIME).err(), Some(ServiceError::InUse));
    let refused = second.set_enabled(SourceName::Telemetry, true);
    assert_eq!(refused, Err(ServiceError::InUse));
    drop(second);
    drop(service);
    assert_eq!(rig.start().overview().problem, None);

    let profile = rig.config.data_dir.join("profile.json");
    let intact = fs::read(&profile).unwrap();
    fs::write(&profile, b"{\"version\":1").unwrap();
    let service = rig.start();
    assert_eq!(service.overview().problem, Some(ServiceError::Profile));
    let refused = service.set_enabled(SourceName::Telemetry, true);
    assert_eq!(refused, Err(ServiceError::Profile));
    drop(service);
    assert_eq!(fs::read(&profile).unwrap(), b"{\"version\":1");
    // A database whose profile is gone is not adopted either.
    fs::remove_file(&profile).unwrap();
    assert_eq!(rig.start().overview().problem, Some(ServiceError::Profile));
    fs::write(&profile, intact).unwrap();
    assert_eq!(rig.start().overview().problem, None);
}

/// Answers every request as Ollama does, with a prompt and reply canary.
fn runtime() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut data = Vec::new();
            let mut buffer = [0; 4096];
            while !String::from_utf8_lossy(&data).contains("end-of-body") {
                match stream.read(&mut buffer) {
                    Ok(n) if n > 0 => data.extend_from_slice(&buffer[..n]),
                    _ => break,
                }
            }
            let body = json!({"model":"synthetic-local","created_at":"2026-01-02T00:00:04Z",
                "response":CANARY,"done":true,"done_reason":"stop","total_duration":9,
                "load_duration":1,"prompt_eval_count":12,"prompt_eval_duration":3,
                "eval_count":7,"eval_duration":4})
            .to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    port
}

fn ask(address: &str, token: &str) -> String {
    let host = address.strip_prefix("http://").unwrap();
    let Ok(mut stream) = TcpStream::connect(host) else {
        return "closed".into();
    };
    let body = json!({"model":"synthetic-local","stream":false,"prompt":CANARY,"z":"end-of-body"})
        .to_string();
    let request = format!(
        "POST /api/generate HTTP/1.1\r\nhost: {host}\r\nauthorization: Bearer {token}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    // A gateway that is just stopping can cut the connection. The empty answer
    // then fails every check that expects a reply.
    let _ = stream.write_all(request.as_bytes());
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    response
}

#[test]
fn a_gateway_records_only_while_on_and_not_paused() {
    let mut rig = Rig::new();
    rig.config.ollama_port = runtime();
    let name = SourceName::Ollama;
    let service = rig.start();
    assert!(service.gateway_token(name).is_err());
    service.set_enabled(name, true).unwrap();
    let running = |s: &Service| source(s, name).gateway.is_some_and(|g| g.running);
    wait_for("gateway", || running(&service));
    let address = source(&service, name).gateway.unwrap().address;
    let token = service.gateway_token(name).unwrap();
    assert_eq!(token.len(), 64);

    assert!(ask(&address, &token).contains(CANARY));
    wait_for("recorded", || requests(&service, name) == 1);
    let usage = service.usage(&ALL_TIME).unwrap();
    assert_eq!(usage.rows[0].output.known.as_deref(), Some("7"));
    let model = usage.rows[0].model.as_deref();
    assert_eq!(model, Some("synthetic-local:latest"));
    assert!(ask(&address, "wrong").starts_with("HTTP/1.1 401"));

    // Paused: the user's tool goes on working and nothing is recorded.
    service.set_paused(true).unwrap();
    assert_eq!(source(&service, name).state, SourceState::Paused);
    assert!(ask(&address, &token).contains(CANARY));
    service.set_paused(false).unwrap();
    assert!(ask(&address, &token).contains(CANARY));
    wait_for("second record", || requests(&service, name) >= 2);
    assert_eq!(requests(&service, name), 2);
    drop(service);

    // Clients keep their configured address and token after a restart.
    let service = rig.start();
    wait_for("gateway", || running(&service));
    assert_eq!(source(&service, name).gateway.unwrap().address, address);
    assert_eq!(service.gateway_token(name).unwrap(), token);
    service.set_enabled(name, false).unwrap();
    wait_for("closed port", || ask(&address, &token) == "closed");
    assert!(service.gateway_token(name).is_err());
    assert_eq!(requests(&service, name), 2);
    drop(service);

    let written = rig.written();
    let key = rig.secrets.entries.lock().unwrap().values().next().cloned();
    for secret in [CANARY, &token, &key.unwrap()] {
        assert!(!written.contains(secret));
    }
}

#[test]
fn claude_quota_shows_its_command_and_then_the_reported_windows() {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut rig = Rig::new();
    // Some systems reach the home folder through a link.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&rig.root, rig.root.join("link")).unwrap();
        rig.config.data_dir = rig.root.join("link/data");
    }
    let name = SourceName::ClaudeQuota;
    let service = rig.start();
    service.set_enabled(name, true).unwrap();
    let command = source(&service, name).quota.unwrap().command.unwrap();
    let parts: Vec<_> = command.split('\'').collect();
    assert_eq!((parts[0], parts[2]), ("", " capture "));
    let (directory, id) = (PathBuf::from(parts[3]), Uuid::parse_str(parts[5]).unwrap());

    let report = json!({"version":"2.1.150","cwd":CANARY,"rate_limits":{
        "five_hour":{"used_percentage":12.5,"resets_at":4_000_000_000_i64},
        "seven_day":{"used_percentage":40,"resets_at":4_000_000_000_i64}}})
    .to_string();
    tokenmeter_claude::collector::capture(&directory, id, report.as_bytes()).unwrap();
    service.refresh();
    let reading = || source(&service, name).quota.and_then(|q| q.reading);
    wait_for("reading", || {
        reading().is_some_and(|r| r["five_hour"]["used_scale4"] == json!(125_000))
    });
    // A quota percentage is never token usage.
    assert!(service.usage(&ALL_TIME).unwrap().rows.is_empty());

    service.set_enabled(name, false).unwrap();
    assert!(tokenmeter_claude::collector::capture(&directory, id, report.as_bytes()).is_err());
    service.set_enabled(name, true).unwrap();
    let renewed = source(&service, name).quota.unwrap().command.unwrap();
    assert_ne!(renewed, command);
    drop(service);
    assert!(!rig.written().contains(CANARY));
}

const CODEX_REPLY: &str = "TM_SYNTHETIC_CODEX_REPLY";

/// Not a test. `install_codex` starts this program again to play Codex.
#[test]
#[ignore = "plays Codex for another test"]
fn synthetic_codex() {
    let Ok(reply) = std::env::var(CODEX_REPLY) else {
        return;
    };
    let reply = fs::read_to_string(reply).unwrap();
    println!();
    for line in std::io::stdin().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        match request["method"].as_str().unwrap() {
            "initialize" => println!("{}", json!({"id": 0, "result": {}})),
            "initialized" => {}
            "account/rateLimits/read" => println!("{reply}"),
            other => panic!("unexpected request {other}"),
        }
    }
}

/// A script around the program, as a package manager installs Codex.
fn install_codex(rig: &Rig, reply: &Value) {
    let folder = rig.root.join("bin");
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("reply.json");
    fs::write(&file, reply.to_string()).unwrap();
    let (file, program) = (file.display(), std::env::current_exe().unwrap());
    let run = format!(
        "\"{}\" synthetic_codex --exact --ignored --nocapture",
        program.display()
    );
    if cfg!(windows) {
        let script = format!("@set {CODEX_REPLY}={file}\r\n@{run}\r\n");
        fs::write(folder.join("codex.cmd"), script).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = format!("#!/bin/sh\n{CODEX_REPLY}='{file}' exec {run}\n");
        fs::write(folder.join("codex"), script).unwrap();
        fs::set_permissions(folder.join("codex"), fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[test]
fn codex_limits_are_asked_only_after_opt_in_and_failures_are_explained() {
    let name = SourceName::CodexQuota;
    let rig = Rig::new();
    install_codex(
        &rig,
        &json!({"id": 1, "result": {"accountId": CANARY, "rateLimits": {"planType": CANARY,
            "primary": {"usedPercent": 25, "windowDurationMins": 300, "resetsAt": 4_000_000_000_i64},
            "secondary": {"usedPercent": 60, "windowDurationMins": 10080, "resetsAt": 1000}}}}),
    );
    let service = rig.start();
    assert_eq!(source(&service, name).state, SourceState::Off);
    assert!(!rig.config.data_dir.exists());
    service.set_enabled(name, true).unwrap();
    wait_for("limits", || !source(&service, name).limits.is_empty());
    let view = source(&service, name);
    assert_eq!(view.state, SourceState::Active);
    assert!(view.last_success_ms.is_some());
    let limits: Vec<_> = view
        .limits
        .iter()
        .map(|l| (l.used_scale4, l.window_minutes, l.stale))
        .collect();
    // The second window has already been reset, so its percentage is history.
    assert_eq!(
        limits,
        [(250_000, Some(300), false), (600_000, Some(10080), true)]
    );
    // A percentage is never token usage, and there is no history to delete.
    assert!(service.usage(&ALL_TIME).unwrap().rows.is_empty());
    assert_eq!(
        service.delete_history(name),
        Err(ServiceError::InvalidInput)
    );
    service.set_enabled(name, false).unwrap();
    assert!(source(&service, name).limits.is_empty());
    drop(service);
    assert!(!rig.written().contains(CANARY));

    let signed_out = Rig::new();
    install_codex(
        &signed_out,
        &json!({"id": 1, "error": {"code": -32600, "message": CANARY}}),
    );
    let missing = Rig::new();
    for (rig, expected) in [
        (&signed_out, SourceState::Unsupported),
        (&missing, SourceState::ToolMissing),
    ] {
        let service = rig.start();
        service.set_enabled(name, true).unwrap();
        wait_for("explanation", || source(&service, name).state == expected);
        assert_eq!(source(&service, name).last_success_ms, None);
    }
}

#[test]
fn alerts_need_a_choice_and_a_current_reading_and_survive_a_restart() {
    let name = SourceName::CodexQuota;
    let rig = Rig::new();
    install_codex(
        &rig,
        &json!({"id": 1, "result": {"rateLimits": {
            "primary": {"usedPercent": 85, "windowDurationMins": 300, "resetsAt": 4_000_000_000_i64},
            "secondary": {"usedPercent": 99, "windowDurationMins": 10080, "resetsAt": 1000}}}}),
    );
    let service = rig.start();
    assert_eq!(service.preferences(), Preferences::default());
    service.set_enabled(name, true).unwrap();
    wait_for("limits", || !source(&service, name).limits.is_empty());
    service.refresh();
    std::thread::sleep(Duration::from_millis(300));
    assert!(service.take_alerts().is_empty());

    let choose = |service: &Service, alert_percent| {
        service.set_preferences(&Preferences {
            run_in_background: true,
            alert_percent,
            ..Preferences::default()
        })
    };
    for invalid in [0, 101] {
        let refused = choose(&service, Some(invalid));
        assert_eq!(refused, Err(ServiceError::InvalidInput));
    }
    choose(&service, Some(80)).unwrap();
    service.refresh();
    let mut alerts = Vec::new();
    wait_for("alert", || {
        alerts.extend(service.take_alerts());
        !alerts.is_empty()
    });
    // The other window was reset long ago, so its 99% means nothing now.
    let titles: Vec<_> = alerts.iter().map(|a| (a.title(), a.percent())).collect();
    assert_eq!(titles, [("Codex, 5-hour window".to_owned(), 85)]);
    let quick = service.quick_view();
    assert!(quick.any_enabled && !quick.paused && quick.problem.is_none());
    assert_eq!(quick.allowances.len(), 2);
    drop(service);

    // The same period does not alert again after a restart.
    let service = rig.start();
    let kept = service.preferences();
    assert_eq!(
        (kept.run_in_background, kept.alert_percent),
        (true, Some(80))
    );
    wait_for("limits", || !source(&service, name).limits.is_empty());
    service.refresh();
    std::thread::sleep(Duration::from_millis(300));
    assert!(service.take_alerts().is_empty());
    // A lower threshold is a new choice.
    choose(&service, Some(70)).unwrap();
    service.refresh();
    wait_for("second alert", || !service.take_alerts().is_empty());
}

#[test]
fn a_second_copy_asks_the_first_one_to_show_its_window() {
    let rig = Rig::new();
    let first = rig.start();
    let wait = Duration::from_millis(200);
    // Nobody collects yet, so there is nothing to show.
    let data = rig.config.data_dir.clone();
    assert!(!Service::show_running_copy(&data, wait));
    assert!(!data.exists());
    first.set_enabled(SourceName::ClaudeHistory, true).unwrap();
    assert!(!first.take_show_request());
    let second = rig.start();
    assert_eq!(second.overview().problem, Some(ServiceError::InUse));
    // Without an answer the request is withdrawn.
    assert!(!Service::show_running_copy(&data, wait));
    assert!(!first.take_show_request());
    std::thread::scope(|scope| {
        let asked = scope.spawn(|| Service::show_running_copy(&data, Duration::from_secs(20)));
        wait_for("request", || first.take_show_request());
        assert!(asked.join().unwrap());
    });
    // Only the copy that collects may answer a request.
    std::fs::write(data.join("show-window"), "").unwrap();
    assert!(!second.take_show_request());
    assert!(first.take_show_request());
    // Once it has stopped, the next copy starts normally.
    drop(first);
    assert!(!Service::show_running_copy(&data, wait));
}

#[test]
fn turning_a_source_off_withdraws_consent_in_the_database_too() {
    let rig = Rig::new();
    let name = SourceName::CodexHistory;
    let recorded_consent = || {
        let text = fs::read_to_string(rig.config.data_dir.join("profile.json")).unwrap();
        let profile: Value = serde_json::from_str(&text).unwrap();
        let settings = &profile["sources"]["codexHistory"];
        let id = |v: &Value| Uuid::parse_str(v.as_str().unwrap()).unwrap();
        let store = Store::open(&rig.config.data_dir.join("tokenmeter.sqlite")).unwrap();
        store
            .require_source(&SourceRegistration {
                id: id(&settings["id"]),
                scope: id(&settings["scope"]),
                host: id(&profile["host"]),
                provider: Provider::Codex,
                scope_kind: ScopeKind::UnknownIsolated,
                kind: SourceKind::Log,
                coverage: Coverage::RequestEvents,
                consented_at_ms: settings["consentedAtMs"].as_i64().unwrap(),
                adapter_version: 1,
            })
            .is_ok()
    };
    let service = rig.start();
    service.set_enabled(name, true).unwrap();
    assert!(recorded_consent());
    service.set_enabled(name, false).unwrap();
    assert!(!recorded_consent());
    service.set_enabled(name, true).unwrap();
    assert!(recorded_consent());
}

fn rate(series: RateSeriesName, price: &str, from_ms: Option<i64>) -> RateInput {
    RateInput {
        series,
        currency: "USD".into(),
        price_per_kwh: price.into(),
        taxes: TaxName::Unknown,
        from_ms,
    }
}

#[test]
fn local_and_cloud_rates_change_independently() {
    use RateSeriesName::{Cloud, Local};
    let rig = Rig::new();
    let service = rig.start();
    for price in [
        "",
        "-1",
        "1e3",
        "0,15",
        "0.1234567",
        "NaN",
        "1234567",
        " 1",
        ".",
    ] {
        let refused = service.set_rate(&rate(Local, price, None));
        assert_eq!(refused, Err(ServiceError::InvalidInput), "{price}");
    }
    let mut unknown = rate(Local, "0.15", None);
    unknown.currency = "QQQ".into();
    assert_eq!(service.set_rate(&unknown), Err(ServiceError::InvalidInput));
    assert!(!rig.config.data_dir.exists());

    service.set_rate(&rate(Local, "0.15", Some(1000))).unwrap();
    service.set_rate(&rate(Cloud, "0.08", Some(500))).unwrap();
    service.set_rate(&rate(Local, "0.2", Some(2000))).unwrap();
    let rates = service.rates().unwrap();
    let shown: Vec<_> = rates
        .iter()
        .map(|r| (r.series, r.micros_per_kwh.as_str(), r.from_ms))
        .collect();
    assert_eq!(shown, [(Local, "200000", 2000), (Cloud, "80000", 500)]);
    for from in [Some(2000), Some(1500), Some(-1), Some(i64::MAX)] {
        let refused = service.set_rate(&rate(Local, "0.3", from));
        assert_eq!(refused, Err(ServiceError::RateOrder));
    }
}

#[test]
fn exports_match_the_window_and_never_replace_a_file() {
    let rig = Rig::new();
    append(&rig.claude(), &[claude_line("msg_a", 5)]);
    let service = rig.start();
    service
        .set_enabled(SourceName::ClaudeHistory, true)
        .unwrap();
    wait_for("import", || {
        requests(&service, SourceName::ClaudeHistory) == 1
    });
    let day = 86_400_000;
    let start = 1_767_312_000_000; // 2026-01-02T00:00:00Z
    let boundaries = [start - day, start, start + day];
    let mut names = Vec::new();
    for format in [ExportFormat::Csv, ExportFormat::Csv, ExportFormat::Json] {
        names.push(service.export(format, &boundaries).unwrap());
    }
    assert_ne!(names[0], names[1]);
    let read = |name: &String| fs::read_to_string(rig.root.join("exports").join(name)).unwrap();
    let csv = read(&names[0]);
    let lines: Vec<_> = csv.lines().collect();
    assert_eq!(lines.len(), 2);
    let columns = |line: &str| line.split(',').count();
    assert_eq!(columns(lines[0]), columns(lines[1]));
    let expected = "2026-01-02T00:00:00Z,2026-01-03T00:00:00Z,claudeHistory,synthetic-claude,1,0,0,200,0,5,0,60,0,40,0,,1,205,0,,0,1,,,";
    assert_eq!(lines[1], expected);
    let json: Value = serde_json::from_str(&read(&names[2])).unwrap();
    assert_eq!(json["usage"]["rows"][0]["output"]["known"], "5");
    // The reasoning count was not reported. Unknown is not zero.
    assert_eq!(json["usage"]["rows"][0]["reasoning"]["known"], Value::Null);
    // Neither is an unknown price.
    assert_eq!(json["usage"]["rows"][0]["listCost"]["nanoUsd"], Value::Null);
    assert_eq!(json["usage"]["rows"][0]["listCost"]["unpriced"], 1);
    for bad in [&[][..], &[5], &[5, 5], &[9, 5]] {
        let refused = service.export(ExportFormat::Csv, bad);
        assert_eq!(refused, Err(ServiceError::InvalidInput));
    }
}

/// A Claude Code record of this moment.
fn claude_line_now(id: &str, output: i64) -> Value {
    let now = time::OffsetDateTime::now_utc();
    let (hour, minute, second, milli) = now.to_hms_milli();
    let mut line = claude_line(id, output);
    line["timestamp"] = json!(format!(
        "{}T{hour:02}:{minute:02}:{second:02}.{milli:03}Z",
        now.date()
    ));
    line
}

#[test]
fn a_task_has_the_usage_between_its_start_and_stop() {
    let rig = Rig::new();
    let claude = SourceName::ClaudeHistory;
    let pause = || std::thread::sleep(Duration::from_millis(15));
    let service = rig.start();
    assert!(service.tasks().unwrap().is_empty());
    service.stop_task().unwrap();
    for bad in ["", " x", "x ", "a\nb", &"x".repeat(81)] {
        assert_eq!(service.start_task(bad), Err(ServiceError::InvalidInput));
    }
    assert!(!rig.config.data_dir.exists());

    service.set_enabled(claude, true).unwrap();
    append(&rig.claude(), &[claude_line_now("msg_before", 1)]);
    pause();
    let name = "=Login, \"page\"";
    service.start_task(name).unwrap();
    assert_eq!(service.overview().task.unwrap().name, name);
    assert_eq!(service.quick_view().task, service.overview().task);
    pause();
    append(&rig.claude(), &[claude_line_now("msg_during", 2)]);
    pause();
    service.stop_task().unwrap();
    assert_eq!(service.overview().task, None);
    pause();
    append(&rig.claude(), &[claude_line_now("msg_after", 4)]);
    service.refresh();
    wait_for("import", || requests(&service, claude) == 3);
    let output = |service: &Service| {
        let task = service.tasks().unwrap().remove(0);
        assert!(task.rows.iter().all(|row| row.bucket == Some(0)));
        let known = task
            .rows
            .first()
            .map(|row| row.output.known.clone().unwrap());
        (known, task.running, task.periods)
    };
    assert_eq!(output(&service), (Some("2".into()), false, 1));
    drop(service);

    // Continued after a restart. The time in between is not part of it.
    let service = rig.start();
    service.start_task(name).unwrap();
    pause();
    append(&rig.claude(), &[claude_line_now("msg_again", 8)]);
    service.refresh();
    wait_for("import", || requests(&service, claude) == 4);
    pause();
    assert_eq!(output(&service), (Some("10".into()), true, 2));
    let export = |format| {
        let name = service.export_tasks(format).unwrap();
        assert!(name.starts_with("tokenmeter-tasks-"));
        fs::read_to_string(rig.root.join("exports").join(name)).unwrap()
    };
    let json: Value = serde_json::from_str(&export(ExportFormat::Json)).unwrap();
    assert_eq!(json["tasks"][0]["rows"][0]["output"]["known"], "10");
    assert_eq!(json["tasks"][0]["stoppedMs"], Value::Null);

    // Deleted usage leaves the task, and a deleted task leaves the usage.
    let csv = export(ExportFormat::Csv);
    let quoted = "\"'=Login, \"\"page\"\"\"";
    let lines: Vec<_> = csv.lines().collect();
    let columns = |line: &str| line.replace(quoted, "").split(',').count();
    assert_eq!(lines.len(), 2);
    assert!(lines[1].starts_with(quoted));
    assert!(lines[1].contains(",claudeHistory,synthetic-claude,2,"));
    assert_eq!(columns(lines[0]), columns(lines[1]));
    let id = service.tasks().unwrap()[0].id;
    service.delete_history(claude).unwrap();
    assert_eq!(output(&service).0, None);
    let empty = export(ExportFormat::Csv);
    assert_eq!(columns(empty.lines().nth(1).unwrap()), columns(lines[0]));
    append(&rig.claude(), &[claude_line_now("msg_last", 16)]);
    service.refresh();
    wait_for("import", || requests(&service, claude) == 1);
    service.delete_task(id).unwrap();
    assert!(service.tasks().unwrap().is_empty());
    assert_eq!(requests(&service, claude), 1);
}

impl Rig {
    fn share(&self) -> PathBuf {
        let share = self.root.join("share");
        fs::create_dir_all(&share).unwrap();
        share
    }
}

/// The reports in a synthetic shared folder.
fn reports(share: &Path) -> Vec<Value> {
    let files = fs::read_dir(share).unwrap().flatten();
    let finished = files.filter(|f| f.path().extension().is_some_and(|e| e == "json"));
    finished
        .filter_map(|f| serde_json::from_slice(&fs::read(f.path()).ok()?).ok())
        .collect()
}

/// All output tokens in a report, by task.
fn reported(report: &Value) -> Vec<(Option<&str>, u64)> {
    let mut sums = Vec::<(Option<&str>, u64)>::new();
    for row in report["rows"].as_array().unwrap() {
        let output = row["counts"]["output"]["known"].as_u64().unwrap();
        let task = row["task"].as_str();
        match sums.iter_mut().find(|(name, _)| *name == task) {
            Some((_, sum)) => *sum += output,
            None => sums.push((task, output)),
        }
    }
    sums.sort_unstable();
    sums
}

#[test]
fn only_usage_from_the_time_of_reporting_reaches_the_shared_folder() {
    let rig = Rig::new();
    let (share, claude) = (rig.share(), SourceName::ClaudeHistory);
    let pause = || std::thread::sleep(Duration::from_millis(15));
    let service = rig.start();
    let refused = service.set_reporting(true, "Dana Example", true);
    assert_eq!(refused, Err(ServiceError::InvalidInput));
    let file = rig.root.join("file");
    fs::write(&file, "").unwrap();
    for bad in [Path::new("share"), &rig.root.join("missing"), &file] {
        let refused = service.set_report_folder(bad);
        assert_eq!(refused, Err(ServiceError::ReportFolder));
    }
    service.forget_report_target().unwrap();
    assert!(!rig.config.data_dir.exists());
    assert_eq!(service.reporting().folder, None);

    // Choosing the folder alone reports nothing.
    service.set_enabled(claude, true).unwrap();
    append(&rig.claude(), &[claude_line_now("msg_before", 1)]);
    service.refresh();
    wait_for("import", || requests(&service, claude) == 1);
    service.set_report_folder(&share).unwrap();
    for bad in ["", " Dana", "Da\nna"] {
        let refused = service.set_reporting(true, bad, true);
        assert_eq!(refused, Err(ServiceError::InvalidInput));
    }
    service.refresh();
    pause();
    assert!(!service.reporting().enabled);
    assert_eq!(fs::read_dir(&share).unwrap().count(), 0);

    pause();
    service.set_reporting(true, "Dana Example", false).unwrap();
    service.start_task("Synthetic task").unwrap();
    pause();
    append(&rig.claude(), &[claude_line_now("msg_task", 2)]);
    pause();
    service.stop_task().unwrap();
    pause();
    append(&rig.claude(), &[claude_line_now("msg_during", 4)]);
    let has = |sums: &[(Option<&str>, u64)]| {
        let all = reports(&share);
        all.len() == 1 && reported(&all[0]) == sums
    };
    service.refresh();
    wait_for("report", || has(&[(None, 6)]));
    wait_for("status", || service.reporting().written_ms.is_some());
    assert_eq!(service.reporting().problem, None);
    // Tasks are reported only if the user allows it.
    service.set_reporting(true, "Dana Example", true).unwrap();
    wait_for("tasks", || has(&[(None, 4), (Some("Synthetic task"), 2)]));
    let refused = service.forget_report_target();
    assert_eq!(refused, Err(ServiceError::InvalidInput));

    // The last report has everything until reporting was turned off.
    pause();
    append(&rig.claude(), &[claude_line_now("msg_last", 8)]);
    pause();
    service.set_reporting(false, "Dana Example", false).unwrap();
    wait_for("last report", || has(&[(None, 14)]));
    pause();
    append(&rig.claude(), &[claude_line_now("msg_off", 16)]);
    service.refresh();
    wait_for("import", || requests(&service, claude) == 5);
    drop(service);
    assert!(has(&[(None, 14)]));

    let service = rig.start();
    pause();
    service.set_reporting(true, "Dana Example", false).unwrap();
    pause();
    append(&rig.claude(), &[claude_line_now("msg_again", 32)]);
    service.refresh();
    wait_for("second period", || has(&[(None, 46)]));

    // Nothing in the report leads back to the computer or the installation.
    let text = fs::read_dir(&share).unwrap().flatten();
    let text: String = text
        .map(|f| fs::read_to_string(f.path()).unwrap())
        .collect();
    let profile = fs::read_to_string(rig.config.data_dir.join("profile.json")).unwrap();
    let profile: Value = serde_json::from_str(&profile).unwrap();
    let source = &profile["sources"]["claudeHistory"];
    for private in [&profile["host"], &source["id"], &source["scope"]] {
        assert!(!text.contains(private.as_str().unwrap()));
    }
    let user = rig.root.file_name().unwrap().to_str().unwrap();
    assert!(!text.contains(CANARY) && !text.contains(user) && !text.contains("msg_"));

    // Another folder gets a new report that has nothing from before.
    let old = reports(&share)[0]["id"].clone();
    service.set_reporting(false, "Dana Example", false).unwrap();
    let other = rig.root.join("other");
    fs::create_dir(&other).unwrap();
    service.set_report_folder(&other).unwrap();
    assert_eq!(service.reporting().name, "");
    service.set_reporting(true, "Dana Example", false).unwrap();
    wait_for("new folder", || reports(&other).len() == 1);
    let new = &reports(&other)[0];
    assert_ne!(new["id"], old);
    assert_eq!(new["rows"], json!([]));
    assert_eq!(reports(&share).len(), 1);
}

#[test]
fn reports_are_added_up_by_person_and_a_lost_folder_stops_nothing_else() {
    let (rig, second) = (Rig::new(), Rig::new());
    let (share, claude) = (rig.share(), SourceName::ClaudeHistory);
    let mut running = Vec::new();
    for (rig, name, output) in [(&rig, "=Dana", 1), (&second, "=DANA", 2)] {
        let service = rig.start();
        service.set_enabled(claude, true).unwrap();
        service.set_report_folder(&share).unwrap();
        service.set_reporting(true, name, false).unwrap();
        std::thread::sleep(Duration::from_millis(15));
        append(&rig.claude(), &[claude_line_now("msg_one", output)]);
        service.refresh();
        running.push(service);
    }
    let sums = || -> Vec<_> {
        reports(&share)
            .iter()
            .flat_map(|r| reported(r)[..].iter().map(|(_, n)| *n).collect::<Vec<_>>())
            .collect()
    };
    wait_for("both reports", || sums().iter().sum::<u64>() == 3);
    fs::write(
        share.join(format!("tokenmeter-report-{}.json", Uuid::nil())),
        "{}",
    )
    .unwrap();

    let service = &running[0];
    for days in [0, -1, 401, i64::MAX] {
        let refused = service.company_report(days);
        assert_eq!(refused.unwrap_err(), ServiceError::InvalidInput);
    }
    let company = service.company_report(1).unwrap();
    assert_eq!((company.people.len(), company.unreadable), (1, 1));
    let person = &company.people[0];
    assert!(person.name.eq_ignore_ascii_case("=dana"));
    assert_eq!((person.computers, person.rows.len()), (2, 1));
    let row = &person.rows[0];
    assert_eq!((row.usage.source, row.usage.requests), (claude, 2));
    assert_eq!(row.usage.output.known.as_deref(), Some("3"));

    let export = |format| {
        let name = service.export_company_report(format, 1).unwrap();
        assert!(name.starts_with("tokenmeter-company-"));
        fs::read_to_string(rig.root.join("exports").join(name)).unwrap()
    };
    let csv = export(ExportFormat::Csv);
    let lines: Vec<_> = csv.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(
        lines[1]
            .to_lowercase()
            .contains(",\"'=dana\",,claudehistory,")
    );
    let columns = |line: &str| line.split(',').count();
    assert_eq!(columns(lines[0]), columns(lines[1]));
    let json: Value = serde_json::from_str(&export(ExportFormat::Json)).unwrap();
    assert_eq!(json["unreadableReports"], 1);
    assert_eq!(json["people"][0]["rows"][0]["counts"]["output"]["known"], 3);

    // The network is gone. Everything else goes on.
    fs::remove_dir_all(&share).unwrap();
    append(&rig.claude(), &[claude_line_now("msg_two", 4)]);
    service.refresh();
    let lost = Some(ServiceError::ReportFolder);
    wait_for("failure", || service.reporting().problem == lost);
    wait_for("import", || requests(service, claude) == 2);
    let gone = service.company_report(1).unwrap_err();
    assert_eq!(gone, ServiceError::ReportFolder);
    fs::create_dir(&share).unwrap();
    service.refresh();
    wait_for("recovery", || {
        service.reporting().problem.is_none() && sums() == [5]
    });
}

#[test]
fn a_server_gets_the_reports_and_its_key_stays_in_the_credential_store() {
    let (rig, manager) = (Rig::new(), Rig::new());
    let claude = SourceName::ClaudeHistory;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let listen = free.local_addr().unwrap();
    drop(free);
    let data = Data::create(&rig.root.join("server"), "127.0.0.1", listen).unwrap();
    let dana = data.add("Dana Example", false).unwrap();
    let service = rig.start();
    // Nothing is stored for a code that does not work.
    let connect = |code: &str| service.set_report_server(code);
    assert_eq!(connect("https://127.0.0.1"), Err(ServiceError::ReportCode));
    assert_eq!(connect(&dana.code()), Err(ServiceError::ReportServer));
    let server = runtime.block_on(Server::start(data.clone())).unwrap();
    let mut other = dana.clone();
    other.certificate = Fingerprint::of(b"synthetic");
    let refused = connect(&other.code());
    assert_eq!(refused, Err(ServiceError::ReportCertificate));
    assert!(!rig.config.data_dir.exists());

    assert_eq!(connect(&dana.code()).as_deref(), Ok("Dana Example"));
    let view = service.reporting();
    assert_eq!((view.folder, view.enabled), (None, false));
    assert_eq!(view.server.unwrap().address, listen.to_string());
    let pause = || std::thread::sleep(Duration::from_millis(15));
    service.set_enabled(claude, true).unwrap();
    append(&rig.claude(), &[claude_line_now("msg_before", 1)]);
    service.refresh();
    wait_for("import", || requests(&service, claude) == 1);
    assert_eq!(reports(&data.reports()).len(), 0);
    // The name belongs to the key, whatever the window says.
    pause();
    service.set_reporting(true, "Someone else", false).unwrap();
    pause();
    append(&rig.claude(), &[claude_line_now("msg_one", 2)]);
    service.refresh();
    let has = |output| {
        let all = reports(&data.reports());
        all.len() == 1 && all[0]["name"] == "Dana Example" && reported(&all[0]) == [(None, output)]
    };
    wait_for("report", || has(2));
    let refused = service.company_report(1).unwrap_err();
    assert_eq!(refused, ServiceError::ReportKey);

    // A new code for the same person continues the same report.
    let new = data.add("Dana Example", false).unwrap();
    service.refresh();
    let lost = Some(ServiceError::ReportKey);
    wait_for("the old key to fail", || {
        service.reporting().problem == lost
    });
    let kim = data.add("Kim Example", true).unwrap();
    assert_eq!(connect(&kim.code()), Err(ServiceError::InvalidInput));
    connect(&new.code()).unwrap();
    pause();
    append(&rig.claude(), &[claude_line_now("msg_two", 4)]);
    service.refresh();
    wait_for("the same report", || has(6));
    drop(service);
    append(&rig.claude(), &[claude_line_now("msg_three", 8)]);
    let service = rig.start();
    wait_for("the report after a restart", || has(14));

    let reader = manager.start();
    reader.set_report_server(&kim.code()).unwrap();
    assert!(reader.reporting().server.unwrap().reader);
    let company = reader.company_report(1).unwrap();
    assert_eq!((company.people.len(), company.unreadable), (1, 0));
    let person = &company.people[0];
    assert_eq!(
        (person.name.as_str(), person.computers),
        ("Dana Example", 1)
    );
    assert_eq!(person.rows[0].usage.output.known.as_deref(), Some("14"));

    let keys = || {
        let entries = rig.secrets.entries.lock().unwrap();
        let names = entries
            .keys()
            .filter(|name| name.starts_with("report-key-"));
        names.count()
    };
    assert_eq!(keys(), 1);
    for file in fs::read_dir(&rig.config.data_dir).unwrap().flatten() {
        let content = fs::read(file.path()).unwrap_or_default();
        let content = String::from_utf8_lossy(&content);
        assert!(!content.contains(&new.key.expose()));
    }
    service.set_reporting(false, "", false).unwrap();
    wait_for("the last report", || service.reporting().problem.is_none());
    service.forget_report_target().unwrap();
    assert_eq!(keys(), 0);
    assert!(service.reporting().server.is_none());
    let _entered = runtime.enter();
    drop(server);
}

#[test]
fn a_listed_model_shows_what_its_requests_would_cost_through_the_api() {
    let rig = Rig::new();
    let mut line = claude_line("msg_a", 5);
    line["message"]["model"] = json!("claude-haiku-4-5-20251001");
    append(&rig.claude(), &[line]);
    let service = rig.start();
    service
        .set_enabled(SourceName::ClaudeHistory, true)
        .unwrap();
    wait_for("import", || {
        requests(&service, SourceName::ClaudeHistory) == 1
    });
    let usage = service.usage(&ALL_TIME).unwrap();
    let cost = usage.rows[0].list_cost.as_ref().unwrap();
    // 100 new, 60 cached, 30 and 10 written and 5 output tokens.
    let nano = 100 * 1_000 + 60 * 100 + 30 * 1_250 + 10 * 2_000 + 5 * 5_000;
    assert_eq!(cost.nano_usd, Some(nano.to_string()));
    assert_eq!((cost.priced, cost.at_least, cost.unpriced), (1, 0, 0));
    let name = service.export(ExportFormat::Csv, &ALL_TIME).unwrap();
    let csv = fs::read_to_string(rig.root.join("exports").join(name)).unwrap();
    assert!(csv.lines().nth(1).unwrap().ends_with(",0.000188500,0,0,,,"));
}

#[test]
fn cloud_energy_follows_the_users_assumption_and_cloud_rate_only() {
    let rig = Rig::new();
    let (claude, codex) = (SourceName::ClaudeHistory, SourceName::CodexHistory);
    append(&rig.claude(), &[claude_line("msg_a", 1_000)]);
    append(&rig.codex(), &[codex_line("resp_a")]);
    let service = rig.start();
    service.set_enabled(claude, true).unwrap();
    service.set_enabled(codex, true).unwrap();
    wait_for("imports", || {
        requests(&service, claude) == 1 && requests(&service, codex) == 1
    });
    let row = |name| {
        let usage = service.usage(&ALL_TIME).unwrap();
        let row = usage.rows.into_iter().find(|r| r.source == name);
        row.unwrap().cloud_energy
    };
    // TokenMeter has no figure of its own.
    assert!(row(claude).is_none());
    let entry = |model: Option<&str>, output: (&str, &str), input: (&str, &str)| EnergyAssumption {
        model: model.map(str::to_owned),
        output_low: output.0.into(),
        output_high: output.1.into(),
        input_low: input.0.into(),
        input_high: input.1.into(),
        source: "Synthetic source".into(),
    };
    let save = |energy_assumptions| {
        service.set_preferences(&Preferences {
            energy_assumptions,
            ..Preferences::default()
        })
    };
    let good = entry(Some("synthetic-claude"), ("0.5", "1.5"), ("0", "0.1"));
    for bad in [
        entry(None, ("2", "1"), ("0", "0")),
        entry(None, ("0", "0"), ("0", "0")),
        entry(None, ("1", "1000.000001"), ("0", "0")),
        entry(None, ("1", "x"), ("0", "0")),
        entry(None, ("1", "2"), ("", "0")),
        entry(Some("not a model"), ("1", "2"), ("0", "0")),
        entry(Some("synthetic-claude"), ("1", "2"), ("0", "0")),
        EnergyAssumption {
            source: " ".into(),
            ..entry(None, ("1", "2"), ("0", "0"))
        },
    ] {
        let refused = save(vec![good.clone(), bad.clone()]);
        assert_eq!(refused, Err(ServiceError::InvalidInput), "{bad:?}");
    }
    save(vec![good]).unwrap();
    let energy = row(claude).unwrap();
    // 1,000 output tokens, and 140 input tokens that were not cached.
    assert_eq!(energy.low_nanowatt_hours, "500000000");
    assert_eq!(energy.high_nanowatt_hours, "1514000000");
    assert_eq!((energy.estimated, energy.without_rate), (1, 1));
    assert!(energy.costs.is_empty());
    let other = row(codex).unwrap();
    assert_eq!((other.estimated, other.left_out), (0, 1));

    let rate = |series, price: &str| RateInput {
        series,
        currency: "USD".into(),
        price_per_kwh: price.into(),
        taxes: TaxName::Unknown,
        from_ms: Some(0),
    };
    // The local rate never prices energy at a provider.
    service.set_rate(&rate(RateSeriesName::Local, "9")).unwrap();
    assert!(row(claude).unwrap().costs.is_empty());
    service
        .set_rate(&rate(RateSeriesName::Cloud, "0.08"))
        .unwrap();
    let energy = row(claude).unwrap();
    let costs: Vec<_> = (energy.costs.iter())
        .map(|c| (&*c.currency, &*c.low_micros, &*c.high_micros))
        .collect();
    // 0.5 and 1.514 Wh at 0.08 per kWh, to the nearest millionth.
    assert_eq!(
        (energy.without_rate, costs),
        (0, vec![("USD", "40", "121")])
    );

    let read = |format| {
        let name = service.export(format, &ALL_TIME).unwrap();
        fs::read_to_string(rig.root.join("exports").join(name)).unwrap()
    };
    let csv = read(ExportFormat::Csv);
    let ends: Vec<_> = (csv.lines().skip(1))
        .map(|line| line.rsplitn(4, ',').take(3).collect::<Vec<_>>())
        .collect();
    assert_eq!(ends, [["0", "1.514000000", "0.500000000"], ["1", "", ""]]);
    let json: Value = serde_json::from_str(&read(ExportFormat::Json)).unwrap();
    assert_eq!(json["energyAssumptions"][0]["source"], "Synthetic source");
}

#[test]
fn subscriptions_are_kept_as_typed_and_refused_when_they_make_no_sense() {
    let rig = Rig::new();
    let service = rig.start();
    let plan = |name: &str, currency: &str, price: &str| Subscription {
        name: name.into(),
        currency: currency.into(),
        price_per_month: price.into(),
    };
    let save = |service: &Service, subscriptions: Vec<Subscription>| {
        service.set_preferences(&Preferences {
            subscriptions,
            ..service.preferences()
        })
    };
    let good = plan("Synthetic plan", "EUR", "20.50");
    let long = "x".repeat(41);
    for bad in [
        plan("", "EUR", "20"),
        plan(" padded", "EUR", "20"),
        plan("two\nlines", "EUR", "20"),
        plan(&long, "EUR", "20"),
        plan("a", "XYZ", "20"),
        plan("a", "eur", "20"),
        plan("a", "EUR", "-20"),
        plan("a", "EUR", "20,50"),
        plan("a", "EUR", "1e3"),
        plan("a", "EUR", ""),
    ] {
        let refused = save(&service, vec![good.clone(), bad.clone()]);
        assert_eq!(refused, Err(ServiceError::InvalidInput), "{bad:?}");
    }
    let refused = save(&service, vec![good.clone(); 21]);
    assert_eq!(refused, Err(ServiceError::InvalidInput));
    save(&service, vec![good.clone()]).unwrap();
    drop(service);
    // An installation from before subscriptions existed still opens.
    let path = rig.config.data_dir.join("profile.json");
    let mut profile: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(rig.start().preferences().subscriptions, [good]);
    let preferences = profile["preferences"].as_object_mut().unwrap();
    preferences.remove("subscriptions").unwrap();
    fs::write(&path, profile.to_string()).unwrap();
    assert_eq!(rig.start().preferences(), Preferences::default());
}

#[test]
fn deleting_history_is_limited_to_one_source_and_is_not_undone_by_the_next_scan() {
    let rig = Rig::new();
    let (claude, codex) = (SourceName::ClaudeHistory, SourceName::CodexHistory);
    append(&rig.claude(), &[claude_line("msg_a", 5)]);
    append(&rig.codex(), &[codex_line("resp_a")]);
    let original = fs::read(rig.claude()).unwrap();
    let service = rig.start();
    service.set_enabled(claude, true).unwrap();
    service.set_enabled(codex, true).unwrap();
    wait_for("imports", || {
        requests(&service, claude) == 1 && requests(&service, codex) == 1
    });
    assert_eq!(service.delete_history(claude), Ok(1));
    assert_eq!(
        (requests(&service, claude), requests(&service, codex)),
        (0, 1)
    );
    assert_eq!(fs::read(rig.claude()).unwrap(), original);
    drop(service);
    let service = rig.start();
    append(&rig.claude(), &[claude_line("msg_b", 6)]);
    service.refresh();
    wait_for("new line only", || requests(&service, claude) == 1);
    let usage = service.usage(&ALL_TIME).unwrap();
    let row = usage.rows.iter().find(|r| r.source == claude).unwrap();
    assert_eq!(row.output.known.as_deref(), Some("6"));
}

#[test]
fn telemetry_reports_sensors_or_says_that_there_are_none() {
    let rig = Rig::new();
    let name = SourceName::Telemetry;
    let service = rig.start();
    service.set_enabled(name, true).unwrap();
    // The result depends on the computer. Both answers are honest ones.
    wait_for("first sample", || {
        source(&service, name).last_success_ms.is_some()
    });
    let view = source(&service, name);
    let expected = match view.sensors.iter().any(|s| s.readable) {
        true => SourceState::Active,
        false => SourceState::Unsupported,
    };
    assert_eq!(view.state, expected);
    service.set_enabled(name, false).unwrap();
    assert_eq!(source(&service, name).state, SourceState::Off);
    assert!(service.delete_history(name).is_ok());
    assert!(service.energy(&ALL_TIME).unwrap().is_empty());
}
