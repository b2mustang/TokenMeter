//! The gateway in front of a synthetic model server, over TLS on loopback with a
//! certificate of a synthetic company. No local AI runtime is used.
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use tokenmeter_remote::{Client, Key, RemoteError};
use tokenmeter_report::{Counts, Day, Origin, Report, Row, Source, read_folder, report_ids};
use tokenmeter_server::*;
use tokio::runtime::Runtime;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName};
use tokio_rustls::rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned, version};
use uuid::Uuid;

const HOST: &str = "models.example.internal";
const PROMPT: &str = "PRIVATE-PROMPT-CANARY";
const ANSWER: &str = "PRIVATE-RESPONSE-CANARY";

/// Answers every request like Ollama and keeps what it received.
struct Runner {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
}

fn runner() -> Runner {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let kept = requests.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut data = Vec::new();
            let mut buffer = [0; 4096];
            // The body of every request in this file ends with this.
            while !data.ends_with(b"}") {
                match stream.read(&mut buffer) {
                    Ok(n) if n > 0 => data.extend_from_slice(&buffer[..n]),
                    _ => break,
                }
            }
            kept.lock().unwrap().push(String::from_utf8(data).unwrap());
            let body = answer();
            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n";
            let _ = write!(stream, "{head}Content-Length: {}\r\n\r\n{body}", body.len());
        }
    });
    Runner { port, requests }
}

fn answer() -> String {
    let message = format!(r#""message":{{"role":"assistant","content":"{ANSWER}"}}"#);
    format!(
        r#"{{"model":"synthetic:8b",{message},"done":true,"prompt_eval_count":30,"eval_count":12}}"#
    )
}

struct Rig {
    root: PathBuf,
    data: Data,
    authority: CertificateDer<'static>,
    runtime: Runtime,
}

impl Rig {
    fn new(provider: ModelProvider, model_port: u16) -> Self {
        let root = std::env::temp_dir().join(format!("tm-models-{}", Uuid::new_v4()));
        let any = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let free = TcpListener::bind(any).unwrap().local_addr().unwrap();
        let mut data = Data::create(&root, "127.0.0.1", free).unwrap();

        let mut authority = CertificateParams::new(vec![]).unwrap();
        authority.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let authority = CertifiedIssuer::self_signed(authority, KeyPair::generate().unwrap());
        let authority = authority.unwrap();
        let key = KeyPair::generate().unwrap();
        let certificate = CertificateParams::new(vec![HOST.into()]).unwrap();
        let certificate = certificate.signed_by(&key, &authority).unwrap();
        fs::write(root.join("models.pem"), certificate.pem()).unwrap();
        fs::write(root.join("models-key.pem"), key.serialize_pem()).unwrap();
        data.set_models(Some(ModelSettings {
            provider,
            listen: any,
            model_port,
            protection: Protection::Certificate {
                certificate: root.join("models.pem"),
                private_key: root.join("models-key.pem"),
            },
        }))
        .unwrap();
        Self {
            data: Data::open(&root).unwrap(),
            authority: authority.der().clone(),
            runtime: Runtime::new().unwrap(),
            root,
        }
    }

    fn start(&self) -> ModelServer {
        let settings = self.data.models().unwrap();
        let started = ModelServer::start(self.data.clone(), settings);
        self.runtime.block_on(started).unwrap()
    }

    /// The status and body of the answer to one chat request.
    fn chat(&self, server: &ModelServer, key: &Key) -> (String, String) {
        let mut roots = RootCertStore::empty();
        roots.add(self.authority.clone()).unwrap();
        let provider = Arc::new(tokenmeter_remote::cryptography());
        let config = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&version::TLS13])
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = ServerName::try_from(HOST).unwrap();
        let connection = ClientConnection::new(Arc::new(config), name).unwrap();
        let stream = TcpStream::connect(server.address()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut stream = StreamOwned::new(connection, stream);
        send(&mut stream, &key.expose())
    }

    fn people(&self) -> Vec<tokenmeter_report::Person> {
        let folder = read_folder(&self.data.reports(), today()).unwrap();
        assert_eq!(folder.unreadable, 0);
        folder.people
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn send(stream: &mut (impl Read + Write), key: &str) -> (String, String) {
    let body = format!(r#"{{"model":"synthetic:8b","prompt":"{PROMPT}"}}"#);
    let head = format!("POST /api/chat HTTP/1.1\r\nHost: {HOST}\r\nAuthorization: Bearer {key}");
    let length = body.len();
    write!(stream, "{head}\r\nContent-Length: {length}\r\n\r\n{body}").unwrap();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    let answer = String::from_utf8(answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    (head[9..12].to_owned(), body.to_owned())
}

fn today() -> Day {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    // One day less, because midnight may pass during a test.
    Day::of(i64::try_from(now.as_millis()).unwrap() - 86_400_000).unwrap()
}

/// Requests, input and output tokens.
fn sums(rows: &[Row]) -> (u64, u64, u64) {
    rows.iter().fold((0, 0, 0), |sum, row| {
        assert_eq!(row.source, Source::Ollama);
        assert_eq!(row.model.as_deref(), Some("synthetic:8b"));
        assert_eq!((&row.task, row.counts.list_cost), (&None, None));
        let known = |count: tokenmeter_report::Count| count.known.unwrap();
        (
            sum.0 + row.counts.requests,
            sum.1 + known(row.counts.input),
            sum.2 + known(row.counts.output),
        )
    })
}

#[test]
fn each_person_is_counted_and_nothing_else_is_kept() {
    let runner = runner();
    let rig = Rig::new(ModelProvider::Ollama, runner.port);
    let reports = rig.runtime.block_on(Server::start(rig.data.clone()));
    let _reports = reports.unwrap();
    let dana = rig.data.add_model_key("Dana Example").unwrap();
    let alex = rig.data.add_model_key("Alex Example").unwrap();
    let models = rig.start();
    for key in [&dana, &dana, &alex] {
        assert_eq!(rig.chat(&models, key), ("200".into(), answer()));
    }
    // The two kinds of keys do not open each other's door.
    let connection = rig.data.add("Dana Example", false).unwrap();
    assert_eq!(rig.chat(&models, &connection.key).0, "401");
    let mut other = connection.clone();
    other.key = dana.clone();
    assert_eq!(Client::new(other).identity(), Err(RemoteError::Refused));
    rig.runtime.block_on(models.stop());

    let people = rig.people();
    let found: Vec<_> = people
        .iter()
        .map(|p| (p.name.as_str(), p.computers, p.model_server, sums(&p.rows)))
        .collect();
    let expected = [
        ("Alex Example", 0, true, (1, 30, 12)),
        ("Dana Example", 0, true, (2, 60, 24)),
    ];
    assert_eq!(found, expected);

    let received = runner.requests.lock().unwrap().join("\n");
    assert_eq!(received.matches(PROMPT).count(), 3);
    for folder in [rig.root.clone(), rig.data.reports()] {
        for file in fs::read_dir(folder).unwrap().flatten() {
            let content = fs::read(file.path()).unwrap_or_default();
            let content = String::from_utf8_lossy(&content);
            for secret in [PROMPT, ANSWER, &dana.expose(), &alex.expose()] {
                assert!(!content.contains(secret), "{}", file.path().display());
            }
        }
    }
    for key in [&dana, &alex] {
        assert!(!received.contains(&key.expose()));
    }

    // All of a person's computers still fit beside the model server's report.
    let client = Client::new(connection);
    for _ in 0..MAX_COMPUTERS {
        let report = Report::new(Uuid::new_v4(), "x".into(), 1, vec![]);
        client.send(&report.unwrap()).unwrap();
    }
    let dana = &rig.people()[1];
    assert_eq!((dana.computers, dana.model_server), (MAX_COMPUTERS, true));
}

#[test]
fn counting_goes_on_after_a_new_start_and_a_new_key() {
    let runner = runner();
    let rig = Rig::new(ModelProvider::Ollama, runner.port);
    let old = rig.data.add_model_key("Dana Example").unwrap();
    let models = rig.start();
    rig.chat(&models, &old);
    let new = rig.data.add_model_key("dana example").unwrap();
    assert_eq!(rig.chat(&models, &old).0, "401");
    assert_eq!(rig.chat(&models, &new).0, "200");
    rig.runtime.block_on(models.stop());

    let models = rig.start();
    assert_eq!(rig.chat(&models, &new).0, "200");
    rig.data.remove("Dana Example").unwrap();
    assert_eq!(rig.chat(&models, &new).0, "401");
    // What someone used before they lost access is still saved.
    rig.runtime.block_on(models.stop());
    assert_eq!(sums(&rig.people()[0].rows), (3, 90, 36));

    // A damaged report is kept aside, and counting starts again.
    let id = report_ids(&rig.data.reports()).unwrap();
    let id = id[0];
    let file = rig.data.reports().join(tokenmeter_report::file_name(id));
    fs::write(&file, "damaged").unwrap();
    let key = rig.data.add_model_key("Dana Example").unwrap();
    let models = rig.start();
    rig.chat(&models, &key);
    rig.runtime.block_on(models.stop());
    assert_eq!(sums(&rig.people()[0].rows), (1, 30, 12));
    let files = fs::read_dir(rig.data.reports()).unwrap().flatten();
    let kept = files.filter(|file| fs::read(file.path()).unwrap() == b"damaged");
    assert_eq!(kept.count(), 1);
}

#[test]
fn a_report_from_a_computer_never_replaces_the_counts_of_the_model_server() {
    let runner = runner();
    let rig = Rig::new(ModelProvider::Ollama, runner.port);
    let reports = rig.runtime.block_on(Server::start(rig.data.clone()));
    let _reports = reports.unwrap();
    let key = rig.data.add_model_key("Dana Example").unwrap();
    let models = rig.start();
    rig.chat(&models, &key);
    rig.runtime.block_on(models.stop());
    let ids = report_ids(&rig.data.reports()).unwrap();
    let id = ids[0];
    let row = Row {
        day: today(),
        source: Source::CodexHistory,
        model: None,
        task: None,
        counts: Counts::default(),
    };
    let mut report = Report::new(id, "x".into(), 1, vec![row]).unwrap();
    report.origin = Origin::ModelServer;
    let client = Client::new(rig.data.add("Dana Example", false).unwrap());
    client.send(&report).unwrap();
    let dana = &rig.people()[0];
    assert_eq!((dana.computers, dana.model_server), (1, true));
    assert_eq!(dana.rows.len(), 2);
}

#[test]
fn only_a_protected_way_or_an_explicit_choice_is_offered() {
    let runner = runner();
    let mut rig = Rig::new(ModelProvider::Ollama, runner.port);
    let key = rig.data.add_model_key("Dana Example").unwrap();
    let models = rig.start();
    let plain = |models: &ModelServer| {
        let stream = TcpStream::connect(models.address()).unwrap();
        let wait = Some(Duration::from_secs(10));
        stream.set_read_timeout(wait).unwrap();
        stream
    };
    let mut stream = plain(&models);
    stream.write_all(b"GET /api/tags HTTP/1.1\r\n\r\n").unwrap();
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    assert!(!String::from_utf8_lossy(&answer).contains("HTTP"));
    rig.runtime.block_on(models.stop());

    let before = rig.data.models().unwrap().clone();
    let with = |certificate: &str, private_key: &str| ModelSettings {
        protection: Protection::Certificate {
            certificate: rig.root.join(certificate),
            private_key: rig.root.join(private_key),
        },
        ..before.clone()
    };
    let foreign = KeyPair::generate().unwrap().serialize_pem();
    fs::write(rig.root.join("foreign.pem"), foreign).unwrap();
    for settings in [
        with("missing.pem", "models-key.pem"),
        with("models.pem", "missing.pem"),
        with("models.pem", "models.pem"),
        with("models.pem", "foreign.pem"),
        with("models-key.pem", "models-key.pem"),
    ] {
        let set = rig.data.clone().set_models(Some(settings));
        assert_eq!(set, Err(ServerError::InvalidCertificate));
    }
    assert_eq!(Data::open(&rig.root).unwrap().models(), Some(&before));

    let unprotected = ModelSettings {
        protection: Protection::None,
        ..before
    };
    rig.data.set_models(Some(unprotected)).unwrap();
    let models = rig.start();
    assert_eq!(send(&mut plain(&models), &key.expose()).0, "200");
    rig.runtime.block_on(models.stop());
}

fn program(arguments: &[&str]) -> (Option<i32>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tokenmeter-server"))
        .args(arguments)
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    let text = String::from_utf8(text).unwrap().replace("\r\n", "\n");
    (output.status.code(), text)
}

/// The program as an administrator runs it. Windows has no command that stops it
/// in the usual way, so there only the start and one request are tested.
#[test]
fn the_program_serves_both_and_saves_when_it_is_stopped() {
    let runner = runner();
    let mut rig = Rig::new(ModelProvider::Ollama, runner.port);
    let unprotected = ModelSettings {
        protection: Protection::None,
        ..rig.data.models().unwrap().clone()
    };
    rig.data.set_models(Some(unprotected)).unwrap();
    let key = rig.data.add_model_key("Dana Example").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tokenmeter-server"))
        .args(["run", rig.root.to_str().unwrap()])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut line = || lines.next().unwrap().unwrap();
    assert!(line().starts_with("Accepting reports on 127.0.0.1:"));
    let models = line();
    let models = models.strip_prefix("Passing on requests to the models on ");
    let models: SocketAddr = models.unwrap().trim_end_matches('.').parse().unwrap();
    assert!(line().starts_with("Warning: "));
    let connection = rig.data.add("Kim Example", false).unwrap();
    assert!(Client::new(connection).identity().is_ok());
    let answer = send(&mut TcpStream::connect(models).unwrap(), &key.expose());
    assert_eq!(answer.0, "200");
    if cfg!(unix) {
        let id = child.id().to_string();
        let stop = Command::new("kill").args(["-TERM", &id]).status();
        assert!(stop.unwrap().success());
        assert!(child.wait().unwrap().success());
        assert_eq!(sums(&rig.people()[0].rows), (1, 30, 12));
    } else {
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

#[test]
fn the_command_line_sets_the_model_server_up() {
    let rig = Rig::new(ModelProvider::LmStudio, 1);
    let folder = rig.root.to_str().unwrap();
    let file = |name: &str| rig.root.join(name).to_str().unwrap().to_owned();
    let (certificate, key) = (file("models.pem"), file("models-key.pem"));
    let models = |options: &[&str]| program(&[&["models", folder][..], options].concat());
    let saved = || Data::open(Path::new(folder)).unwrap().models().cloned();

    assert_eq!(models(&["--off"]).0, Some(0));
    assert_eq!(saved(), None);
    let (status, text) = program(&["add", folder, "Dana Example", "--models"]);
    assert_eq!(status, Some(1));
    assert!(text.contains("Set up the model server first"));

    let tls = ["--certificate", &certificate, "--key", &key];
    for wrong in [
        &[][..],
        &["--provider", "ollama"],
        &["--provider", "ollama", "--certificate", &certificate],
        &["--provider", "ollama", "--port"],
        &["--provider", "other", "--unprotected"],
        &[&tls[..], &["--provider", "ollama", "--unprotected"]].concat(),
        &tls,
    ] {
        assert_eq!(models(wrong).0, Some(2), "{wrong:?}");
    }
    assert_eq!(saved(), None);

    let (status, text) = models(&[&["--provider", "ollama"][..], &tls].concat());
    assert_eq!(status, Some(0));
    assert!(text.contains("https://127.0.0.1:47801"));
    let settings = saved().unwrap();
    assert_eq!(
        (settings.model_port, settings.listen.port()),
        (11_434, 47_801)
    );

    let (status, text) = program(&["add", folder, "Dana Example", "--models"]);
    assert_eq!(status, Some(0));
    assert!(text.lines().any(|line| Key::parse(line).is_some()));
    assert_eq!(
        program(&["add", folder, "Kim Example", "--reader"]).0,
        Some(0)
    );
    assert_eq!(
        program(&["add", folder, "Kim Example", "--models"]).0,
        Some(0)
    );
    let listed = "Dana Example: uses models\nKim Example: reports, reads everyone, uses models\n";
    assert_eq!(program(&["list", folder]).1, listed);
    assert_eq!(program(&["remove", folder, "Kim Example"]).0, Some(0));
    let listed = "Dana Example: uses models\nKim Example: no access\n";
    assert_eq!(program(&["list", folder]).1, listed);

    let ports = ["--port", "47802", "--model-port", "4321"];
    let open = ["--provider", "lmstudio", "--unprotected"];
    let (status, text) = models(&[&open[..], &ports].concat());
    assert_eq!(status, Some(0));
    assert!(text.contains("Warning") && text.contains("http://127.0.0.1:47802"));
    let settings = saved().unwrap();
    assert_eq!(
        (settings.model_port, settings.listen.port()),
        (4_321, 47_802)
    );
}
