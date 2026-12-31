//! The server and the real client over TLS on loopback, with synthetic reports.
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use tokenmeter_remote::{Address, Client, Connection, Fingerprint, Identity, Key, RemoteError};
use tokenmeter_report::{Counts, Day, Report, Row, Source, read_folder, report_ids};
use tokenmeter_server::{Data, MAX_COMPUTERS, Server, ServerError};
use tokio::runtime::Runtime;
use uuid::Uuid;

const NOW: i64 = 1_767_182_400_000;
const DAY_MS: i64 = 86_400_000;

struct Rig {
    root: PathBuf,
    data: Data,
    runtime: Runtime,
    server: Option<Server>,
}

impl Rig {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("tm-server-{}", Uuid::new_v4()));
        // The port in the codes is replaced by the one that the system chose.
        let free = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let listen = free.local_addr().unwrap();
        drop(free);
        let data = Data::create(&root, "127.0.0.1", listen).unwrap();
        let runtime = Runtime::new().unwrap();
        let server = runtime.block_on(Server::start(data.clone())).unwrap();
        Self {
            root,
            data,
            runtime,
            server: Some(server),
        }
    }

    fn address(&self) -> SocketAddr {
        self.server.as_ref().unwrap().address()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _entered = self.runtime.enter();
        self.server = None;
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn row(day: i64, input: u64) -> Row {
    let mut counts = Counts {
        requests: 1,
        ..Counts::default()
    };
    counts.input.known = Some(input);
    Row {
        day: Day::of(NOW + day * DAY_MS).unwrap(),
        source: Source::Ollama,
        model: Some("synthetic:8b".into()),
        task: None,
        counts,
    }
}

fn report(id: Uuid, name: &str, rows: Vec<Row>) -> Report {
    Report::new(id, name.into(), 15, rows).unwrap()
}

/// Requests and input tokens by person.
fn sums(folder: &tokenmeter_report::Folder) -> Vec<(&str, usize, u64)> {
    let input = |rows: &[Row]| rows.iter().filter_map(|r| r.counts.input.known).sum();
    let people = folder.people.iter();
    people
        .map(|p| (p.name.as_str(), p.computers, input(&p.rows)))
        .collect()
}

#[test]
fn reports_arrive_under_the_name_of_the_key_and_only_readers_see_them() {
    let rig = Rig::new();
    let first = Day::of(NOW).unwrap();
    let dana = Client::new(rig.data.add("Dana Example", false).unwrap());
    let alex = Client::new(rig.data.add("Alex Example", false).unwrap());
    let manager = Client::new(rig.data.add("Kim Example", true).unwrap());
    let identity = |name: &str, reader| Identity {
        name: name.into(),
        reader,
    };
    assert_eq!(dana.identity(), Ok(identity("Dana Example", false)));
    assert_eq!(manager.identity(), Ok(identity("Kim Example", true)));

    let (laptop, desktop) = (Uuid::new_v4(), Uuid::new_v4());
    let old = row(-1, 1_000);
    dana.send(&report(laptop, "Dana Example", vec![row(0, 1)]))
        .unwrap();
    dana.send(&report(laptop, "Dana Example", vec![old, row(0, 2)]))
        .unwrap();
    dana.send(&report(desktop, "Dana Example", vec![row(1, 4)]))
        .unwrap();
    // The same number and another person's name change nothing for that person.
    alex.send(&report(laptop, "Dana Example", vec![row(0, 8)]))
        .unwrap();
    let all = manager.read(first).unwrap();
    assert_eq!(sums(&all), [("Alex Example", 1, 8), ("Dana Example", 2, 6)]);
    assert_eq!(all.unreadable, 0);
    assert!(all.people.iter().all(|p| p.reported_at_ms > NOW));
    // The folder has the form of a shared folder, so it can be read as one.
    assert_eq!(read_folder(&rig.data.reports(), first).unwrap(), all);
    assert_eq!(dana.read(first), Err(RemoteError::Refused));

    fs::write(
        rig.data
            .reports()
            .join(format!("tokenmeter-report-{laptop}.json")),
        "{}",
    )
    .unwrap();
    let all = manager.read(first).unwrap();
    assert_eq!((all.people.len(), all.unreadable), (2, 1));
    // A new code can also take the right to read away.
    let manager = Client::new(rig.data.add("Kim Example", false).unwrap());
    assert_eq!(manager.read(first), Err(RemoteError::Refused));
    // A list that breaks off is an error, not a company without reports.
    let manager = Client::new(rig.data.add("Kim Example", true).unwrap());
    fs::remove_dir_all(rig.data.reports()).unwrap();
    assert_eq!(manager.read(first), Err(RemoteError::Unreachable));
}

#[test]
fn only_the_right_certificate_and_a_current_key_are_accepted() {
    let rig = Rig::new();
    let (first, laptop) = (Day::of(NOW).unwrap(), Uuid::new_v4());
    let code = rig.data.add("Dana Example", true).unwrap().code();
    let connection = Connection::parse(&code).unwrap();
    let client = Client::new(connection.clone());
    client.send(&report(laptop, "x", vec![row(0, 1)])).unwrap();

    let wrong = |change: fn(&mut Connection)| {
        let mut connection = connection.clone();
        change(&mut connection);
        Client::new(connection)
    };
    let other = wrong(|c| c.certificate = Fingerprint::of(b"synthetic"));
    assert_eq!(other.identity(), Err(RemoteError::Certificate));
    let other = wrong(|c| c.key = Key::generate().unwrap());
    assert_eq!(other.identity(), Err(RemoteError::Refused));
    assert_eq!(other.read(first), Err(RemoteError::Refused));
    let other = other.send(&report(laptop, "x", vec![row(0, 9)]));
    assert_eq!(other, Err(RemoteError::Refused));
    let other = wrong(|c| c.address = Address::new("127.0.0.1", 1).unwrap());
    assert_eq!(other.identity(), Err(RemoteError::Unreachable));

    // A new key replaces the old one, and the reports stay with the person.
    let new = Client::new(rig.data.add("dana example", true).unwrap());
    assert_eq!(client.identity(), Err(RemoteError::Refused));
    new.send(&report(laptop, "x", vec![row(0, 2)])).unwrap();
    assert_eq!(sums(&new.read(first).unwrap()), [("Dana Example", 1, 2)]);
    // So does a person who comes back.
    rig.data.remove("DANA EXAMPLE").unwrap();
    assert_eq!(new.identity(), Err(RemoteError::Refused));
    let again = rig.data.remove("Dana Example");
    assert_eq!(again, Err(ServerError::UnknownPerson));
    let back = Client::new(rig.data.add("Dana Example", true).unwrap());
    back.send(&report(laptop, "x", vec![row(0, 3)])).unwrap();
    assert_eq!(sums(&back.read(first).unwrap()), [("Dana Example", 1, 3)]);

    // Without TLS there is no answer that says anything.
    let mut plain = TcpStream::connect(rig.address()).unwrap();
    plain
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    plain
        .write_all(b"GET /v1/person HTTP/1.1\r\nHost: x\r\n\r\n")
        .unwrap();
    let mut answer = Vec::new();
    let _ = plain.read_to_end(&mut answer);
    assert!(!String::from_utf8_lossy(&answer).contains("HTTP"));

    // Keys exist only in the codes, never in a file of the server.
    let key = connection.key.expose();
    for file in fs::read_dir(&rig.root).unwrap().flatten() {
        let content = fs::read(file.path()).unwrap_or_default();
        assert!(!String::from_utf8_lossy(&content).contains(&key));
    }
}

#[test]
fn one_person_cannot_fill_the_server() {
    let rig = Rig::new();
    let dana = Client::new(rig.data.add("Dana Example", false).unwrap());
    let alex = Client::new(rig.data.add("Alex Example", false).unwrap());
    let computers: Vec<_> = (0..=MAX_COMPUTERS).map(|_| Uuid::new_v4()).collect();
    for id in &computers[..MAX_COMPUTERS] {
        dana.send(&report(*id, "x", vec![])).unwrap();
    }
    let more = dana.send(&report(computers[MAX_COMPUTERS], "x", vec![]));
    assert_eq!(more, Err(RemoteError::Answer));
    // Known computers and other people go on.
    dana.send(&report(computers[0], "x", vec![row(0, 1)]))
        .unwrap();
    alex.send(&report(computers[0], "x", vec![])).unwrap();
    let files = report_ids(&rig.data.reports()).unwrap();
    assert_eq!(files.len(), MAX_COMPUTERS + 1);
}

fn program(arguments: &[&str]) -> (Option<i32>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tokenmeter-server"))
        .args(arguments)
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    (output.status.code(), String::from_utf8(text).unwrap())
}

#[test]
fn the_command_line_sets_up_a_server_and_manages_people() {
    let root = std::env::temp_dir().join(format!("tm-server-{}", Uuid::new_v4()));
    let folder = root.to_str().unwrap();
    let setup = |address| program(&["setup", folder, "--address", address, "--port", "47801"]);
    assert_eq!(program(&["list", folder]).0, Some(1));
    assert_eq!(setup("https://reports.example").0, Some(1));
    assert!(!Path::new(folder).exists());
    // A folder that the administrator prepared is used as it is.
    fs::create_dir(&root).unwrap();
    assert_eq!(setup("reports.example").0, Some(0));
    let certificate = || fs::read(root.join("certificate.der")).unwrap();
    let first = certificate();
    let (status, text) = setup("reports.example");
    assert_eq!(status, Some(1));
    assert!(text.contains("already has a server"));
    assert_eq!(certificate(), first);

    let (status, text) = program(&["add", folder, "Dana Example", "--reader"]);
    assert_eq!(status, Some(0));
    let code = text.lines().find_map(Connection::parse).unwrap();
    assert_eq!(code.address.to_string(), "reports.example:47801");
    assert_eq!(program(&["add", folder, "Alex Example"]).0, Some(0));
    assert_eq!(program(&["add", folder, " "]).0, Some(1));
    assert_eq!(program(&["remove", folder, "Alex Example"]).0, Some(0));
    assert_eq!(program(&["remove", folder, "Kim Example"]).0, Some(1));
    let listed = program(&["list", folder]).1;
    let expected = "Alex Example: no access\nDana Example: reports, reads everyone\n";
    assert_eq!(listed.replace("\r\n", "\n"), expected);
    // The last one works only when Windows starts the program as a service.
    for wrong in [
        &[][..],
        &["run"],
        &["add", folder],
        &["setup", folder],
        &["service", folder],
    ] {
        let (status, text) = program(wrong);
        assert_eq!(status, Some(2));
        assert!(text.contains("tokenmeter-server setup"));
    }
    #[cfg(unix)]
    for (file, mode) in [
        ("", 0o700),
        ("private-key.der", 0o600),
        ("people.json", 0o600),
    ] {
        use std::os::unix::fs::PermissionsExt;
        let permissions = fs::metadata(root.join(file)).unwrap().permissions();
        assert_eq!(permissions.mode() & 0o777, mode, "{file}");
    }
    fs::remove_dir_all(root).unwrap();
}
