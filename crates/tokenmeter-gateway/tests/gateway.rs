//! The gateway between a raw synthetic client and a raw synthetic runtime, over
//! real loopback sockets. No local AI runtime is used.
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokenmeter_core::storage::{
    Coverage, Provider, ScopeKind, SourceKind, SourceRegistration, Store, StoreError,
};
use tokenmeter_core::usage_store::{ModelSelection, Outcome, TimeSelection, UsageQuery};
use tokenmeter_gateway::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::timeout;
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(10);
const PROMPT: &str = "PRIVATE-PROMPT-CANARY";
const ANSWER: &str = "PRIVATE-RESPONSE-CANARY";

/// A runtime that keeps each request and answers with scripted parts. After each
/// part but the last it waits for a permit, so a test controls the timing.
struct Runtime {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
    go: mpsc::Sender<()>,
    disconnected: mpsc::Receiver<()>,
}

async fn read_request(stream: &mut TcpStream) -> String {
    let mut data = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let text = String::from_utf8_lossy(&data).to_string();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .filter_map(|l| l.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map_or(0, |(_, value)| value.trim().parse().unwrap());
            if body.len() >= length {
                return text;
            }
        }
        let n = stream.read(&mut buffer).await.unwrap_or(0);
        if n == 0 {
            return String::from_utf8_lossy(&data).to_string();
        }
        data.extend_from_slice(&buffer[..n]);
    }
}

async fn runtime(parts: Vec<String>) -> Runtime {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let (go, mut permits) = mpsc::channel(16);
    let (gone, disconnected) = mpsc::channel(16);
    let kept = requests.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let request = read_request(&mut stream).await;
            kept.lock().unwrap().push(request);
            for (index, part) in parts.iter().enumerate() {
                if index > 0 {
                    let mut byte = [0];
                    tokio::select! {
                        permit = permits.recv() => if permit.is_none() { return },
                        // Reading ends only when the gateway closes the connection.
                        _ = stream.read(&mut byte) => { let _ = gone.send(()).await; break }
                    }
                }
                let _ = stream.write_all(part.as_bytes()).await;
            }
        }
    });
    Runtime {
        address,
        requests,
        go,
        disconnected,
    }
}

struct Rig {
    gateway: Gateway,
    token: AccessToken,
    observed: mpsc::Receiver<ObservedRequest>,
}

async fn gateway(provider: Provider, upstream: SocketAddr) -> Rig {
    let token = AccessToken::generate().unwrap();
    let (sender, observed) = mpsc::channel(16);
    let config = GatewayConfig {
        provider,
        port: 0,
        upstream,
        token: token.clone(),
    };
    Rig {
        gateway: Gateway::start(config, sender).await.unwrap(),
        token,
        observed,
    }
}

impl Rig {
    async fn open(&self, request: &str) -> TcpStream {
        let mut stream = TcpStream::connect(self.gateway.address()).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        stream
    }

    async fn send(&self, request: &str) -> String {
        let mut stream = self.open(request).await;
        let mut response = Vec::new();
        let read = timeout(WAIT, stream.read_to_end(&mut response)).await;
        read.expect("the gateway closes after one response")
            .unwrap();
        String::from_utf8(response).unwrap()
    }

    async fn next(&mut self) -> ObservedRequest {
        timeout(WAIT, self.observed.recv()).await.unwrap().unwrap()
    }

    fn post(&self, path: &str, headers: &str) -> String {
        let body = format!(r#"{{"model":"synthetic","prompt":"{PROMPT}"}}"#);
        format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\n{headers}Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    fn bearer(&self) -> String {
        format!("Authorization: Bearer {}\r\n", self.token.expose())
    }
}

fn response(media: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {media}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

const FINAL: &str = concat!(
    r#"{"model":"synthetic:7b","done":true,"done_reason":"stop","response":"PRIVATE-RESPONSE-CANARY","#,
    r#""prompt_eval_count":11,"eval_count":18,"eval_duration":600}"#
);

fn stream_head() -> String {
    "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nTransfer-Encoding: chunked\r\n\r\n"
        .to_owned()
}

fn chunk(body: &str) -> String {
    format!("{:x}\r\n{body}\r\n", body.len())
}

fn dechunk(mut body: &str) -> String {
    let mut out = String::new();
    while let Some((size, rest)) = body.split_once("\r\n") {
        let size = usize::from_str_radix(size, 16).unwrap();
        out.push_str(&rest[..size]);
        body = &rest[(size + 2).min(rest.len())..];
    }
    out
}

#[tokio::test]
async fn a_response_passes_unchanged_and_its_counters_are_observed_once() {
    let runtime = runtime(vec![response("application/json", FINAL)]).await;
    let mut rig = gateway(Provider::Ollama, runtime.address).await;
    let headers = format!(
        "{}Accept-Encoding: gzip\r\nConnection: X-Hop\r\nX-Hop: 1\r\nX-Kept: 2\r\n",
        rig.bearer()
    );
    let reply = rig.send(&rig.post("/api/generate?x=1", &headers)).await;
    assert!(reply.starts_with("HTTP/1.1 200 OK"));
    assert_eq!(reply.split_once("\r\n\r\n").unwrap().1, FINAL);
    let seen = rig.next().await;
    assert_eq!(seen.outcome, Outcome::Complete);
    assert_eq!(
        (seen.reported.input, seen.reported.output),
        (Some(11), Some(18))
    );
    assert_eq!(seen.durations.output_eval_duration_ns, Some(600));
    let debug = format!("{seen:?} {:?}", rig.gateway.status());
    assert!(!debug.contains(PROMPT) && !debug.contains(ANSWER));

    let request = runtime.requests.lock().unwrap()[0].to_lowercase();
    assert!(request.starts_with("post /api/generate?x=1 http/1.1\r\n"));
    assert!(request.contains(&format!("host: {}\r\n", runtime.address)));
    assert!(request.contains("x-kept: 2") && request.contains(&PROMPT.to_lowercase()));
    for removed in [
        "authorization",
        "accept-encoding",
        "x-hop",
        rig.token.expose(),
    ] {
        assert!(!request.contains(removed), "{removed}");
    }
    rig.gateway.stop().await;
    assert!(rig.observed.recv().await.is_none());
}

#[tokio::test]
async fn streamed_parts_arrive_as_sent_and_not_at_the_end() {
    let first = format!(r#"{{"model":"synthetic:7b","response":"{ANSWER}","done":false}}"#) + "\n";
    let last = format!("{FINAL}\n");
    let parts = vec![stream_head() + &chunk(&first), chunk(&last) + "0\r\n\r\n"];
    let runtime = runtime(parts).await;
    let mut rig = gateway(Provider::Ollama, runtime.address).await;
    let mut client = rig.open(&rig.post("/api/generate", &rig.bearer())).await;
    let mut received = Vec::new();
    let mut buffer = [0; 1024];
    // The runtime sends the second part only after the client has the first.
    while !String::from_utf8_lossy(&received).contains(ANSWER) {
        let n = timeout(WAIT, client.read(&mut buffer))
            .await
            .unwrap()
            .unwrap();
        assert_ne!(n, 0);
        received.extend_from_slice(&buffer[..n]);
    }
    assert!(rig.observed.try_recv().is_err());
    runtime.go.send(()).await.unwrap();
    client.read_to_end(&mut received).await.unwrap();
    let text = String::from_utf8(received).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    assert!(head.to_lowercase().contains("application/x-ndjson"));
    assert_eq!(dechunk(body), first + &last);
    let seen = rig.next().await;
    assert_eq!(
        (seen.reported.input, seen.reported.output),
        (Some(11), Some(18))
    );
}

#[tokio::test]
async fn a_client_that_leaves_cancels_the_runtime_and_is_recorded_without_counters() {
    let part = chunk("{\"model\":\"synthetic:7b\",\"done\":false}\n");
    // Leaving during the stream, and leaving before any response has started.
    for (parts, wait_for_data) in [
        (vec![stream_head() + &part, "never sent".into()], true),
        (vec![String::new(), "never sent".into()], false),
    ] {
        let mut runtime = runtime(parts).await;
        let mut rig = gateway(Provider::Ollama, runtime.address).await;
        let mut client = rig.open(&rig.post("/api/chat", &rig.bearer())).await;
        if wait_for_data {
            let mut buffer = [0; 1024];
            assert_ne!(client.read(&mut buffer).await.unwrap(), 0);
        } else {
            while runtime.requests.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        drop(client);
        timeout(WAIT, runtime.disconnected.recv())
            .await
            .unwrap()
            .unwrap();
        let seen = rig.next().await;
        assert_eq!(seen.outcome, Outcome::Canceled);
        assert_eq!((seen.reported.input, seen.reported.output), (None, None));
    }
}

#[tokio::test]
async fn interrupted_and_failed_responses_are_recorded_and_rejected_ones_are_counted() {
    let cut = stream_head() + &chunk("{\"model\":\"synthetic\",\"done\":false}\n") + "0\r\n\r\n";
    let status = |code: &str| format!("HTTP/1.1 {code}\r\nContent-Length: 2\r\n\r\n{{}}");
    for (part, outcome) in [
        (cut, Some(Outcome::Partial)),
        (status("500 Internal Server Error"), Some(Outcome::Failed)),
        (status("404 Not Found"), None),
    ] {
        let expected = part.split("\r\n").next().unwrap().to_owned();
        let runtime = runtime(vec![part]).await;
        let mut rig = gateway(Provider::Ollama, runtime.address).await;
        let reply = rig.send(&rig.post("/api/chat", &rig.bearer())).await;
        assert!(reply.starts_with(&expected));
        assert_eq!(rig.gateway.status().rejected, u64::from(outcome.is_none()));
        match outcome {
            Some(outcome) => assert_eq!(rig.next().await.outcome, outcome),
            None => assert!(rig.observed.try_recv().is_err()),
        }
    }
}

#[tokio::test]
async fn only_a_valid_token_reaches_the_runtime() {
    let runtime = runtime(vec![response("application/json", FINAL)]).await;
    let mut rig = gateway(Provider::Ollama, runtime.address).await;
    let token = rig.token.expose().to_owned();
    let wrong = token.replace(|c: char| c.is_ascii_digit(), "a") + "b";
    for (path, headers) in [
        ("/api/chat".to_owned(), String::new()),
        (
            "/api/chat".to_owned(),
            format!("Authorization: Bearer {}\r\n", &wrong[..64]),
        ),
        (
            "/api/chat".to_owned(),
            format!("Authorization: Bearer {}\r\n", &token[..63]),
        ),
        (format!("/{}/api/chat", token.to_uppercase()), String::new()),
        (format!("/api/chat?token={token}"), String::new()),
        ("/".to_owned(), String::new()),
    ] {
        let reply = rig.send(&rig.post(&path, &headers)).await;
        assert!(reply.starts_with("HTTP/1.1 401"), "{path}");
        assert!(!reply.contains(&token) && !reply.contains(PROMPT));
    }
    assert_eq!(rig.gateway.status().refused, 6);
    assert!(runtime.requests.lock().unwrap().is_empty());

    // As a base URL or an API key. The runtime's own credential still reaches it.
    for (path, headers) in [
        (
            format!("/{token}/api/chat"),
            "Authorization: Bearer runtime-key\r\n".to_owned(),
        ),
        ("/api/chat".to_owned(), format!("x-api-key: {token}\r\n")),
    ] {
        let reply = rig.send(&rig.post(&path, &headers)).await;
        assert!(reply.starts_with("HTTP/1.1 200"));
        rig.next().await;
    }
    let requests = runtime.requests.lock().unwrap();
    assert!(requests[0].contains("Bearer runtime-key"));
    for request in requests.iter() {
        assert!(request.starts_with("POST /api/chat HTTP/1.1\r\n"));
        assert!(!request.contains(&token));
    }
}

#[tokio::test]
async fn a_request_cannot_choose_another_destination() {
    let runtime = runtime(vec![response("application/json", FINAL)]).await;
    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let elsewhere = other.local_addr().unwrap();
    let rig = gateway(Provider::Ollama, runtime.address).await;
    let auth = rig.bearer();
    let absolute = rig.post(&format!("http://{elsewhere}/api/chat"), &auth);
    assert!(rig.send(&absolute).await.starts_with("HTTP/1.1 400"));
    let connect = format!("CONNECT {elsewhere} HTTP/1.1\r\nHost: {elsewhere}\r\n{auth}\r\n");
    assert!(rig.send(&connect).await.starts_with("HTTP/1.1 400"));
    assert!(runtime.requests.lock().unwrap().is_empty());
    // A Host header or a path that looks like a host still goes to the runtime.
    for path in ["/api/tags".to_owned(), format!("//{elsewhere}/x")] {
        let request = format!("GET {path} HTTP/1.1\r\nHost: {elsewhere}\r\n{auth}\r\n");
        assert!(rig.send(&request).await.starts_with("HTTP/1.1 200"));
    }
    for request in runtime.requests.lock().unwrap().iter() {
        assert!(
            request
                .to_lowercase()
                .contains(&format!("host: {}\r\n", runtime.address))
        );
    }
    let accepted = timeout(Duration::from_millis(100), other.accept()).await;
    assert!(accepted.is_err());
}

#[tokio::test]
async fn configuration_allows_only_a_loopback_runtime_that_is_not_the_gateway() {
    let (sender, _observed) = mpsc::channel(1);
    let start = |provider, upstream: &str, port| {
        let config = GatewayConfig {
            provider,
            port,
            upstream: upstream.parse().unwrap(),
            token: AccessToken::generate().unwrap(),
        };
        Gateway::start(config, sender.clone())
    };
    for upstream in [
        "192.0.2.1:11434",
        "0.0.0.0:11434",
        "[::]:11434",
        "127.0.0.1:0",
    ] {
        let result = start(Provider::Ollama, upstream, 0).await;
        assert_eq!(
            result.err(),
            Some(GatewayError::InvalidUpstream),
            "{upstream}"
        );
    }
    let result = start(Provider::Codex, "127.0.0.1:11434", 0).await;
    assert_eq!(result.err(), Some(GatewayError::UnsupportedProvider));

    let gateway = start(Provider::Ollama, "[::1]:9", 0).await.unwrap();
    let address = gateway.address();
    assert_eq!(address.ip().to_string(), "127.0.0.1");
    let taken = start(Provider::Ollama, "127.0.0.1:9", address.port()).await;
    assert_eq!(taken.err(), Some(GatewayError::PortUnavailable));
    gateway.stop().await;
    let itself = start(Provider::Ollama, &address.to_string(), address.port()).await;
    assert_eq!(itself.err(), Some(GatewayError::InvalidUpstream));
    assert!(TcpStream::connect(address).await.is_err());

    assert!(AccessToken::from_stored(&"A".repeat(64)).is_err());
    let token = AccessToken::from_stored(&"a".repeat(64)).unwrap();
    assert!(!format!("{token:?}").contains("aaa"));
}

#[tokio::test]
async fn oversized_and_undeliverable_requests_are_not_recorded() {
    let runtime = runtime(vec![response("application/json", FINAL)]).await;
    let mut rig = gateway(Provider::Ollama, runtime.address).await;
    let request = format!(
        "POST /api/chat HTTP/1.1\r\nHost: localhost\r\n{}Content-Length: {}\r\n\r\n",
        rig.bearer(),
        MAX_REQUEST_BYTES + 1
    );
    assert!(rig.send(&request).await.starts_with("HTTP/1.1 413"));
    assert!(runtime.requests.lock().unwrap().is_empty());
    // An endpoint without readable usage is forwarded and counted as a gap.
    rig.send(&rig.post("/api/embed", &rig.bearer())).await;
    assert_eq!(rig.gateway.status().unread, 1);

    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = closed.local_addr().unwrap();
    drop(closed);
    let mut offline = gateway(Provider::Ollama, address).await;
    let reply = offline
        .send(&offline.post("/api/chat", &offline.bearer()))
        .await;
    assert!(reply.starts_with("HTTP/1.1 502"));
    assert_eq!(offline.gateway.status().unreachable, 1);
    for rig in [&mut rig, &mut offline] {
        assert!(rig.observed.try_recv().is_err());
    }
}

#[tokio::test]
async fn a_refused_client_learns_why_even_while_it_is_still_sending() {
    let runtime = runtime(vec![]).await;
    let rig = gateway(Provider::Ollama, runtime.address).await;
    let closed = {
        let unused = TcpListener::bind("127.0.0.1:0").await.unwrap();
        unused.local_addr().unwrap()
    };
    let unreachable = gateway(Provider::Ollama, closed).await;
    // Far more than the socket buffers hold.
    let body = "x".repeat(8 << 20);
    let wrong = "Authorization: Bearer wrong\r\n".to_owned();
    for (rig, credential, status, times) in [
        (&rig, wrong, "401", 5),
        (&unreachable, unreachable.bearer(), "502", 1),
    ] {
        for _ in 0..times {
            let mut stream = TcpStream::connect(rig.gateway.address()).await.unwrap();
            let head = format!(
                "POST /api/chat HTTP/1.1\r\nhost: x\r\n{credential}content-length: {}\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(body.as_bytes()).await.unwrap();
            let mut reply = String::new();
            stream.read_to_string(&mut reply).await.unwrap();
            assert!(reply.starts_with(&format!("HTTP/1.1 {status}")), "{reply}");
        }
    }
    // This client sends nothing until it is allowed to, so it is told at once.
    let start = std::time::Instant::now();
    let asks_first =
        "POST /api/chat HTTP/1.1\r\nhost: x\r\nexpect: 100-continue\r\ncontent-length: 9\r\n\r\n";
    assert!(rig.send(asks_first).await.starts_with("HTTP/1.1 401"));
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[tokio::test]
async fn a_full_queue_drops_the_observation_and_not_the_response() {
    let runtime = runtime(vec![response("application/json", FINAL)]).await;
    let rig = gateway(Provider::Ollama, runtime.address).await;
    for _ in 0..17 {
        let reply = rig.send(&rig.post("/api/chat", &rig.bearer())).await;
        assert!(reply.ends_with(FINAL));
    }
    assert_eq!(rig.gateway.status().lost, 1);
}

#[tokio::test]
async fn observations_are_stored_once_and_without_text() {
    let runtime = runtime(vec![response("application/json", FINAL)]).await;
    let mut rig = gateway(Provider::Ollama, runtime.address).await;
    let mut requests = Vec::new();
    // The same prompt sent twice is two requests.
    for _ in 0..2 {
        rig.send(&rig.post("/api/generate", &rig.bearer())).await;
        requests.push(rig.next().await);
    }
    let directory = std::env::temp_dir().join(format!("tm-gateway-{}", Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    let mut db = Store::open(&directory.join("synthetic.sqlite")).unwrap();
    let source = SourceRegistration {
        id: Uuid::from_u128(1),
        scope: Uuid::from_u128(2),
        host: Uuid::from_u128(3),
        provider: Provider::Ollama,
        scope_kind: ScopeKind::LocalRuntime,
        kind: SourceKind::Gateway,
        coverage: Coverage::RequestEvents,
        consented_at_ms: 0,
        adapter_version: ADAPTER_VERSION,
    };
    let key = [4; 32];
    let unregistered = store_requests(&mut db, &source, &key, 9, &requests);
    assert_eq!(unregistered, Err(StoreError::Invalid));
    db.register_source(&source).unwrap();
    // Repeating the batch after an uncertain result adds nothing.
    store_requests(&mut db, &source, &key, 9, &requests).unwrap();
    store_requests(&mut db, &source, &key, 9, &requests).unwrap();
    let query = UsageQuery {
        scope: source.scope,
        host: source.host,
        model: ModelSelection::Any,
        time: TimeSelection::All,
    };
    let usage = db.usage_summary(query).unwrap();
    assert_eq!((usage.canonical_events, usage.included_events), (2, 2));
    assert_eq!(usage.input.known_sum, Some(22));
    assert_eq!(usage.output.known_sum, Some(36));
    assert_eq!(usage.total.known_sum, Some(58));
    let groups = db.usage_breakdown(source.scope, source.host, &[0, i64::MAX], &[]);
    assert_eq!(groups.unwrap()[0].model.as_deref(), Some("synthetic:7b"));

    db.set_source_consent(source.id, source.scope, None)
        .unwrap();
    let revoked = store_requests(&mut db, &source, &key, 9, &requests);
    assert_eq!(revoked, Err(StoreError::Invalid));
    for entry in std::fs::read_dir(&directory).unwrap() {
        let content = std::fs::read(entry.unwrap().path()).unwrap();
        for marker in [PROMPT, ANSWER, rig.token.expose()] {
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

#[cfg(feature = "shared")]
mod shared {
    use super::*;

    struct Two;

    impl People for Two {
        fn person(&self, key: &[u8]) -> Option<[u8; 16]> {
            match key {
                b"synthetic-key-of-dana" => Some([1; 16]),
                b"synthetic-key-of-alex" => Some([2; 16]),
                _ => None,
            }
        }
    }

    async fn rig(provider: Provider, upstream: SocketAddr) -> Result<Rig, GatewayError> {
        let (sender, observed) = mpsc::channel(16);
        let config = SharedConfig {
            provider,
            listen: "127.0.0.1:0".parse().unwrap(),
            upstream,
            people: Arc::new(Two),
            tls: None,
        };
        Ok(Rig {
            gateway: Gateway::start_shared(config, sender).await?,
            token: AccessToken::generate().unwrap(),
            observed,
        })
    }

    #[tokio::test]
    async fn requests_belong_to_the_person_whose_key_they_have() {
        let body = r#"{"model":"synthetic:8b","done":true,"prompt_eval_count":3,"eval_count":2}"#;
        let runtime = runtime(vec![response("application/json", body)]).await;
        let mut rig = rig(Provider::Ollama, runtime.address).await.unwrap();
        let dana = rig.post(
            "/api/chat",
            "Authorization: Bearer synthetic-key-of-dana\r\n",
        );
        assert!(rig.send(&dana).await.ends_with(body));
        let first = rig.next().await;
        assert_eq!(
            (first.person, first.reported.output),
            (Some([1; 16]), Some(2))
        );
        let alex = rig.post("/synthetic-key-of-alex/v1/chat/completions", "");
        rig.send(&alex).await;
        assert_eq!(rig.next().await.person, Some([2; 16]));

        for headers in [
            "",
            "Authorization: Bearer synthetic-key-of-kim\r\n",
            &rig.bearer(),
        ] {
            let answer = rig.send(&rig.post("/api/chat", headers)).await;
            assert!(answer.starts_with("HTTP/1.1 401"));
        }
        let requests = runtime.requests.lock().unwrap().join("\n");
        assert_eq!(requests.matches(PROMPT).count(), 2);
        assert!(!requests.contains("synthetic-key"));
    }

    #[tokio::test]
    async fn people_can_use_models_but_not_manage_them() {
        let runtime = runtime(vec![response("application/json", "{}")]).await;
        let rig = rig(Provider::Ollama, runtime.address).await.unwrap();
        let send = async |method: &str, path: &str| {
            let key = "x-api-key: synthetic-key-of-dana\r\n";
            let request = format!("{method} {path} HTTP/1.1\r\nHost: x\r\n{key}\r\n");
            rig.send(&request).await[9..12].to_owned()
        };
        for (method, path) in [
            ("GET", "/api/tags"),
            ("GET", "/v1/models"),
            ("POST", "/api/show"),
            ("POST", "/api/generate"),
        ] {
            assert_eq!(send(method, path).await, "200", "{method} {path}");
        }
        for (method, path) in [
            ("DELETE", "/api/delete"),
            ("POST", "/api/pull"),
            ("POST", "/api/create"),
            ("POST", "/api/push"),
            ("POST", "/api/copy"),
            ("POST", "/api/blobs/sha256:0"),
            ("POST", "//api/pull"),
            ("POST", "/api/chat/../pull"),
            ("GET", "/api/unknown"),
        ] {
            assert_eq!(send(method, path).await, "403", "{method} {path}");
        }
        assert_eq!(runtime.requests.lock().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn the_model_server_has_to_be_on_the_same_computer() {
        for (provider, upstream) in [
            (Provider::Ollama, "10.0.0.5:11434"),
            (Provider::Ollama, "127.0.0.1:0"),
            (Provider::Codex, "127.0.0.1:1"),
        ] {
            assert!(rig(provider, upstream.parse().unwrap()).await.is_err());
        }
    }
}
