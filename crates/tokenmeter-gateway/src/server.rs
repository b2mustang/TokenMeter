//! The HTTP server. For the desktop it listens on 127.0.0.1 only. It requires a
//! token and connects to one approved loopback address, whatever a request asks
//! for.
use std::convert::Infallible;
use std::error::Error;
use std::fmt;
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll, ready};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use http_body_util::{BodyExt, Either, Full, LengthLimitError, Limited};
use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::http::uri::PathAndQuery;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode, Uri};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokenmeter_core::storage::Provider;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::{JoinHandle, JoinSet};

use crate::observe::{End, Observer, Protocol};
use crate::record::ObservedRequest;

pub const MAX_REQUEST_BYTES: usize = 64 << 20;
const MAX_CONNECTIONS: usize = 64;
#[cfg(feature = "shared")]
const MAX_SHARED_CONNECTIONS: usize = 256;
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const DISCARD_TIMEOUT: Duration = Duration::from_secs(2);

/// A random secret that a client presents to use the gateway. Its `Debug` form
/// is redacted. The caller decides where to keep it.
#[derive(Clone, Eq, PartialEq)]
pub struct AccessToken(String);

impl AccessToken {
    pub fn generate() -> Result<Self, GatewayError> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|_| GatewayError::Random)?;
        Ok(Self(bytes.iter().map(|b| format!("{b:02x}")).collect()))
    }

    /// Accept a stored token in the exact form `generate` produces.
    pub fn from_stored(value: &str) -> Result<Self, GatewayError> {
        if value.len() != 64
            || !value
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(GatewayError::InvalidToken);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Compare without stopping at the first difference.
    fn matches(&self, candidate: &[u8]) -> bool {
        candidate.len() == self.0.len()
            && candidate
                .iter()
                .zip(self.0.as_bytes())
                .fold(0, |difference, (a, b)| difference | (a ^ b))
                == 0
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(redacted)")
    }
}

#[derive(Clone, Debug)]
pub struct GatewayConfig {
    pub provider: Provider,
    /// Port on 127.0.0.1. Zero selects a free one.
    pub port: u16,
    /// The approved runtime. Must be a loopback address.
    pub upstream: SocketAddr,
    pub token: AccessToken,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GatewayError {
    UnsupportedProvider,
    /// The runtime address is not loopback, or is the gateway itself.
    InvalidUpstream,
    InvalidToken,
    PortUnavailable,
    Random,
}

impl fmt::Display for GatewayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl Error for GatewayError {}

/// Counts since the gateway started, for coverage reporting.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct GatewayStatus {
    /// Requests without a valid token.
    pub refused: u64,
    /// Forwarded POST requests to an endpoint whose usage is not read.
    pub unread: u64,
    /// Requests that the runtime answered with a client error.
    pub rejected: u64,
    /// Requests that never reached the runtime.
    pub unreachable: u64,
    /// Observations dropped because the receiver was full or closed.
    pub lost: u64,
}

#[derive(Default)]
struct Counters {
    refused: AtomicU64,
    unread: AtomicU64,
    rejected: AtomicU64,
    unreachable: AtomicU64,
    lost: AtomicU64,
}

fn count(counter: &AtomicU64) {
    counter.fetch_add(1, Ordering::Relaxed);
}

pub(crate) enum Access {
    /// Everything on this computer that knows the token.
    Token(AccessToken),
    #[cfg(feature = "shared")]
    People(Arc<dyn crate::shared::People>),
}

/// The outcome of a check that succeeded: whose key it was, if there are several.
type Person = Option<[u8; 16]>;

impl Access {
    fn check(&self, candidate: &[u8]) -> Option<Person> {
        match self {
            Self::Token(token) => token.matches(candidate).then_some(None),
            #[cfg(feature = "shared")]
            Self::People(people) => people.person(candidate).map(Some),
        }
    }
}

pub(crate) struct Shared {
    provider: Provider,
    upstream: SocketAddr,
    access: Access,
    observed: mpsc::Sender<ObservedRequest>,
    counters: Counters,
}

/// A running gateway. Dropping it stops listening and ends open requests.
pub struct Gateway {
    address: SocketAddr,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

impl Gateway {
    /// Listen on 127.0.0.1. Start only after the user has opted in. Observations
    /// go to `observed`, and a full channel never delays a response.
    pub async fn start(
        config: GatewayConfig,
        observed: mpsc::Sender<ObservedRequest>,
    ) -> Result<Self, GatewayError> {
        let listen = SocketAddr::from((Ipv4Addr::LOCALHOST, config.port));
        let access = Access::Token(config.token);
        let (provider, upstream) = (config.provider, config.upstream);
        Self::listen(
            listen,
            provider,
            upstream,
            access,
            observed,
            Transport::Plain,
        )
        .await
    }

    pub(crate) async fn listen(
        listen: SocketAddr,
        provider: Provider,
        upstream: SocketAddr,
        access: Access,
        observed: mpsc::Sender<ObservedRequest>,
        transport: Transport,
    ) -> Result<Self, GatewayError> {
        if !matches!(provider, Provider::Ollama | Provider::LmStudio) {
            return Err(GatewayError::UnsupportedProvider);
        }
        if !upstream.ip().is_loopback() || upstream.port() == 0 {
            return Err(GatewayError::InvalidUpstream);
        }
        let listener = TcpListener::bind(listen)
            .await
            .map_err(|_| GatewayError::PortUnavailable)?;
        let address = listener
            .local_addr()
            .map_err(|_| GatewayError::PortUnavailable)?;
        if address.port() == upstream.port() {
            return Err(GatewayError::InvalidUpstream);
        }
        let shared = Arc::new(Shared {
            provider,
            upstream,
            access,
            observed,
            counters: Counters::default(),
        });
        let task = tokio::spawn(accept(listener, shared.clone(), transport));
        Ok(Self {
            address,
            shared,
            task,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn status(&self) -> GatewayStatus {
        let c = &self.shared.counters;
        let get = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        GatewayStatus {
            refused: get(&c.refused),
            unread: get(&c.unread),
            rejected: get(&c.rejected),
            unreachable: get(&c.unreachable),
            lost: get(&c.lost),
        }
    }

    /// Stop, and wait until the port is free and open requests are recorded.
    pub async fn stop(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// How bytes cross the way between a client and this gateway.
#[derive(Clone)]
pub(crate) enum Transport {
    Plain,
    #[cfg(feature = "shared")]
    Tls(tokio_rustls::TlsAcceptor),
}

async fn accept(listener: TcpListener, shared: Arc<Shared>, transport: Transport) {
    let most = match shared.access {
        Access::Token(_) => MAX_CONNECTIONS,
        #[cfg(feature = "shared")]
        Access::People(_) => MAX_SHARED_CONNECTIONS,
    };
    let slots = Arc::new(Semaphore::new(most));
    // Dropped with this task, which ends every open connection.
    let mut connections = JoinSet::new();
    loop {
        let Ok(slot) = slots.clone().acquire_owned().await else {
            return;
        };
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        while connections.try_join_next().is_some() {}
        let _ = stream.set_nodelay(true);
        let (shared, transport) = (shared.clone(), transport.clone());
        connections.spawn(async move {
            match transport {
                Transport::Plain => serve(stream, shared).await,
                #[cfg(feature = "shared")]
                Transport::Tls(tls) => {
                    let accepted = tokio::time::timeout(HEADER_TIMEOUT, tls.accept(stream));
                    if let Ok(Ok(stream)) = accepted.await {
                        serve(stream, shared).await;
                    }
                }
            }
            drop(slot);
        });
    }
}

async fn serve(stream: impl AsyncRead + AsyncWrite + Unpin, shared: Arc<Shared>) {
    let service = service_fn(move |request| {
        let shared = shared.clone();
        async move { Ok::<_, Infallible>(handle(request, shared).await) }
    });
    // One request per connection, so a disconnect always belongs to it.
    let _ = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT)
        .keep_alive(false)
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

/// Reports a request that reached the runtime exactly once, however it ends.
struct Recorder {
    observer: Option<Observer>,
    person: Person,
    shared: Arc<Shared>,
}

impl Recorder {
    fn finish(&mut self, end: End) {
        let Some(reading) = self.observer.take().and_then(|o| o.finish(end)) else {
            return;
        };
        let mut id = [0; 32];
        let sent = getrandom::fill(&mut id).is_ok()
            && self
                .shared
                .observed
                .try_send(ObservedRequest {
                    id,
                    person: self.person,
                    provider: self.shared.provider,
                    ended_at_ms: now_ms(),
                    outcome: reading.outcome,
                    model: reading.model,
                    reported: reading.reported,
                    durations: reading.durations,
                })
                .is_ok();
        if !sent {
            count(&self.shared.counters.lost);
        }
    }

    fn discard(&mut self) {
        self.observer = None;
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.finish(End::Dropped);
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// The runtime's response body, unchanged, read by the observer as it passes.
struct Observed {
    inner: Incoming,
    recorder: Option<Recorder>,
}

impl Observed {
    fn finish(&mut self, end: End) {
        if let Some(mut recorder) = self.recorder.take() {
            recorder.finish(end);
        }
    }
}

impl Body for Observed {
    type Data = Bytes;
    type Error = hyper::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, hyper::Error>>> {
        let this = self.get_mut();
        let frame = ready!(Pin::new(&mut this.inner).poll_frame(cx));
        match &frame {
            Some(Ok(frame)) => {
                if let Some((recorder, data)) = this.recorder.as_mut().zip(frame.data_ref())
                    && let Some(observer) = &mut recorder.observer
                {
                    observer.push(data);
                }
            }
            Some(Err(_)) => this.finish(End::Error),
            None => this.finish(End::Eof),
        }
        Poll::Ready(frame)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for Observed {
    fn drop(&mut self) {
        // A body of known length is dropped after its last byte, without a
        // further poll that would report its end.
        self.finish(if self.inner.is_end_stream() {
            End::Eof
        } else {
            End::Dropped
        });
    }
}

type Outgoing = Response<Either<Observed, Full<Bytes>>>;

/// A fixed reply. It never repeats anything from the request or the runtime.
fn reply(status: StatusCode, message: &'static str) -> Outgoing {
    let mut response = Response::new(Either::Right(Full::new(Bytes::from_static(
        message.as_bytes(),
    ))));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// Answer without forwarding. The rest of the request is read and discarded
/// first: closing a connection with unread data resets it, and the client could
/// lose the reply that explains the refusal.
async fn refuse(
    status: StatusCode,
    message: &'static str,
    headers: &HeaderMap,
    mut body: Incoming,
) -> Outgoing {
    // A client that asks before it sends its body is waiting for this answer.
    if !headers.contains_key(header::EXPECT) {
        let discard = async { while let Some(Ok(_)) = body.frame().await {} };
        let _ = tokio::time::timeout(DISCARD_TIMEOUT, discard).await;
    }
    reply(status, message)
}

/// Remove headers that describe one connection rather than the message.
fn strip_connection_headers(headers: &mut HeaderMap) {
    let named: Vec<HeaderName> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| name.trim().parse().ok())
        .collect();
    for name in named {
        headers.remove(name);
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        headers.remove(name);
    }
}

/// Check the token and return whose it is and the path to forward. The token is
/// accepted as the first path segment, for clients that only take a base URL, or
/// as a bearer or API key header. It is removed everywhere, so the runtime never
/// receives it.
fn authorize(
    access: &Access,
    uri: &Uri,
    headers: &mut HeaderMap,
) -> Option<(Person, PathAndQuery)> {
    let mut authorized = None;
    for name in [header::AUTHORIZATION, HeaderName::from_static("x-api-key")] {
        let person = headers.get_all(&name).iter().find_map(|value| {
            let value = value.as_bytes();
            access.check(value.strip_prefix(b"Bearer ").unwrap_or(value))
        });
        if person.is_some() {
            headers.remove(&name);
            authorized = person;
        }
    }
    let path = uri.path();
    let (first, rest) = match path[1..].split_once('/') {
        Some((first, _)) => (first, &path[first.len() + 1..]),
        None => (&path[1..], "/"),
    };
    let path = match access.check(first.as_bytes()) {
        Some(person) => {
            authorized = Some(person);
            rest
        }
        None => path,
    };
    let person = authorized?;
    let target = match uri.query() {
        Some(query) => format!("{path}?{query}").parse().ok(),
        None => path.parse().ok(),
    };
    Some((person, target?))
}

fn exceeds_limit(error: &hyper::Error) -> bool {
    let mut source = error.source();
    while let Some(error) = source {
        if error.is::<LengthLimitError>() {
            return true;
        }
        source = error.source();
    }
    false
}

async fn handle(request: Request<Incoming>, shared: Arc<Shared>) -> Outgoing {
    let (mut parts, body) = request.into_parts();
    // Only a plain path is meaningful here. An absolute URL asks for a proxy.
    if parts.uri.authority().is_some() || !parts.uri.path().starts_with('/') {
        const INVALID: &str = r#"{"error":"invalid request"}"#;
        return refuse(StatusCode::BAD_REQUEST, INVALID, &parts.headers, body).await;
    }
    let authorized = authorize(&shared.access, &parts.uri, &mut parts.headers);
    let Some((person, target)) = authorized else {
        count(&shared.counters.refused);
        const TOKEN: &str = r#"{"error":"missing or invalid gateway token"}"#;
        return refuse(StatusCode::UNAUTHORIZED, TOKEN, &parts.headers, body).await;
    };
    #[cfg(feature = "shared")]
    if matches!(shared.access, Access::People(_))
        && !crate::shared::is_use(shared.provider, &parts.method, target.path())
    {
        const USE: &str = r#"{"error":"this gateway only passes on the use of models"}"#;
        return refuse(StatusCode::FORBIDDEN, USE, &parts.headers, body).await;
    }
    const TOO_LARGE: &str = r#"{"error":"request is too large for the gateway"}"#;
    if body.size_hint().lower() > MAX_REQUEST_BYTES as u64 {
        let status = StatusCode::PAYLOAD_TOO_LARGE;
        return refuse(status, TOO_LARGE, &parts.headers, body).await;
    }
    const UNREACHABLE: &str = r#"{"error":"local runtime is not reachable"}"#;
    let connected = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(shared.upstream));
    let Ok(Ok(stream)) = connected.await else {
        count(&shared.counters.unreachable);
        return refuse(StatusCode::BAD_GATEWAY, UNREACHABLE, &parts.headers, body).await;
    };
    let _ = stream.set_nodelay(true);
    let Ok((mut sender, connection)) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await
    else {
        count(&shared.counters.unreachable);
        return refuse(StatusCode::BAD_GATEWAY, UNREACHABLE, &parts.headers, body).await;
    };
    // Dropping the request or the response body closes this connection, so the
    // runtime sees the same cancellation it would see without the gateway.
    tokio::spawn(async move {
        let _ = connection.await;
    });

    let mut recorder = None;
    if parts.method == Method::POST {
        match Protocol::for_path(shared.provider, target.path()) {
            Some(protocol) => {
                recorder = Some(Recorder {
                    observer: Some(Observer::new(shared.provider, protocol)),
                    person,
                    shared: shared.clone(),
                });
            }
            None => count(&shared.counters.unread),
        }
    }
    strip_connection_headers(&mut parts.headers);
    parts.headers.remove(header::EXPECT);
    // Counters cannot be read from a compressed response.
    parts.headers.remove(header::ACCEPT_ENCODING);
    let host = HeaderValue::from_str(&shared.upstream.to_string());
    parts
        .headers
        .insert(header::HOST, host.expect("a socket address is ASCII"));
    let mut forwarded = Request::new(Limited::new(body, MAX_REQUEST_BYTES));
    *forwarded.method_mut() = parts.method;
    *forwarded.uri_mut() = Uri::from(target);
    *forwarded.headers_mut() = parts.headers;

    let response = match sender.send_request(forwarded).await {
        Ok(response) => response,
        Err(error) => {
            let too_large = exceeds_limit(&error);
            if let Some(recorder) = &mut recorder {
                if too_large {
                    // The runtime never received the whole request.
                    recorder.discard();
                } else {
                    recorder.finish(End::Error);
                }
            }
            return if too_large {
                reply(StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE)
            } else {
                reply(
                    StatusCode::BAD_GATEWAY,
                    r#"{"error":"local runtime closed the connection"}"#,
                )
            };
        }
    };
    let (mut parts, inner) = response.into_parts();
    strip_connection_headers(&mut parts.headers);
    if let Some(recorder) = &mut recorder {
        if parts.status.is_client_error() {
            count(&shared.counters.rejected);
            recorder.discard();
        } else if let Some(observer) = &mut recorder.observer {
            if parts.status.is_success() {
                let content_type = parts.headers.get(header::CONTENT_TYPE);
                let encoding = parts.headers.get(header::CONTENT_ENCODING);
                observer.begin(
                    content_type.and_then(|value| value.to_str().ok()),
                    encoding.is_some_and(|value| value != "identity"),
                );
            } else {
                observer.fail();
            }
        }
    }
    Response::from_parts(parts, Either::Left(Observed { inner, recorder }))
}
