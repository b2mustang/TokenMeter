//! The network side. TLS comes first, then the key, and only then anything else
//! that a request says.
use std::convert::Infallible;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use http_body_util::{BodyExt, Either, Full, LengthLimitError, Limited};
use hyper::body::{Body, Bytes, Frame, Incoming};
use hyper::header::{self, HeaderMap};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokenmeter_remote::{Identity, Key, PERSON_PATH, REPORT_PATH, REPORTS_PATH};
use tokenmeter_report::{Day, MAX_BYTES, Report, report_ids};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::{JoinHandle, JoinSet, spawn_blocking};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_rustls::rustls::{ServerConfig, version};

use crate::data::{Data, Person, ServerError, StoreFailure};

/// Installations that report under one key. More looks like a mistake or abuse.
pub const MAX_COMPUTERS: usize = 20;
const MAX_CONNECTIONS: usize = 256;
/// These hold a whole report or read the whole folder.
const MAX_UPLOADS: usize = 8;
const MAX_READS: usize = 2;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(180);
const DISCARD_TIMEOUT: Duration = Duration::from_secs(2);

struct Shared {
    data: Data,
    writing: Mutex<()>,
    uploads: Semaphore,
    reads: Arc<Semaphore>,
}

/// A running server. Dropping it stops listening and ends open connections.
pub struct Server {
    address: SocketAddr,
    task: JoinHandle<()>,
}

impl Server {
    pub async fn start(data: Data) -> Result<Self, ServerError> {
        let certificate = CertificateDer::from(data.certificate()?);
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(data.private_key()?));
        // Both files have to be complete, and the list of people readable.
        data.people()?;
        let provider = Arc::new(tokenmeter_remote::cryptography());
        let config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&version::TLS13])
            .map(|builder| builder.with_no_client_auth())
            .and_then(|builder| builder.with_single_cert(vec![certificate], key))
            .map_err(|_| ServerError::Missing)?;
        let listener = TcpListener::bind(data.listen()).await;
        let listener = listener.map_err(|_| ServerError::PortUnavailable)?;
        let address = listener.local_addr();
        let shared = Arc::new(Shared {
            data,
            writing: Mutex::new(()),
            uploads: Semaphore::new(MAX_UPLOADS),
            reads: Arc::new(Semaphore::new(MAX_READS)),
        });
        Ok(Self {
            address: address.map_err(|_| ServerError::PortUnavailable)?,
            task: tokio::spawn(accept(
                listener,
                TlsAcceptor::from(Arc::new(config)),
                shared,
            )),
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Wait for as long as the server runs.
    pub async fn wait(mut self) {
        let _ = (&mut self.task).await;
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn accept(listener: TcpListener, tls: TlsAcceptor, shared: Arc<Shared>) {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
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
        let (tls, shared) = (tls.clone(), shared.clone());
        connections.spawn(async move {
            let served = serve(stream, tls, shared);
            let _ = tokio::time::timeout(CONNECTION_TIMEOUT, served).await;
            drop(slot);
        });
    }
}

async fn serve(stream: TcpStream, tls: TlsAcceptor, shared: Arc<Shared>) {
    let accepted = tokio::time::timeout(HANDSHAKE_TIMEOUT, tls.accept(stream)).await;
    // Whoever does not speak TLS gets no answer from anything behind it.
    let Ok(Ok(stream)) = accepted else {
        return;
    };
    let service = service_fn(move |request| {
        let shared = shared.clone();
        async move { Ok::<_, Infallible>(handle(request, shared).await) }
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT)
        .keep_alive(false)
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

enum Line {
    Report(Bytes),
    End,
}

/// One report in each line. If the reports cannot all be read, the connection
/// breaks, so that a part never looks like the whole.
struct Lines(mpsc::Receiver<Line>);

impl Body for Lines {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<io::Result<Frame<Bytes>>>> {
        Poll::Ready(match ready!(self.get_mut().0.poll_recv(cx)) {
            Some(Line::Report(line)) => Some(Ok(Frame::data(line))),
            Some(Line::End) => None,
            None => Some(Err(io::ErrorKind::UnexpectedEof.into())),
        })
    }
}

type Outgoing = Response<Either<Full<Bytes>, Lines>>;

fn reply(status: StatusCode, content: Vec<u8>) -> Outgoing {
    let mut response = Response::new(Either::Left(Full::new(content.into())));
    *response.status_mut() = status;
    response
}

/// Answer without using the body. A little of it is read first, because closing
/// a connection with unread data can lose the answer.
async fn refuse(status: StatusCode, mut body: Incoming) -> Outgoing {
    let discard = async { while let Some(Ok(_)) = body.frame().await {} };
    let _ = tokio::time::timeout(DISCARD_TIMEOUT, discard).await;
    reply(status, Vec::new())
}

fn key(headers: &HeaderMap) -> Option<Key> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    Key::parse(value.strip_prefix("Bearer ")?)
}

async fn handle(request: Request<Incoming>, shared: Arc<Shared>) -> Outgoing {
    let (parts, body) = request.into_parts();
    let Some(key) = key(&parts.headers) else {
        return refuse(StatusCode::UNAUTHORIZED, body).await;
    };
    let found = {
        let shared = shared.clone();
        spawn_blocking(move || shared.data.person_with(&key)).await
    };
    let person = match found {
        Ok(Ok(Some(person))) => person,
        Ok(Ok(None)) => return refuse(StatusCode::UNAUTHORIZED, body).await,
        _ => return refuse(StatusCode::INTERNAL_SERVER_ERROR, body).await,
    };
    match (&parts.method, parts.uri.path()) {
        (&Method::GET, PERSON_PATH) => {
            let identity = Identity {
                name: person.name,
                reader: person.reader,
            };
            let content = serde_json::to_vec(&identity);
            reply(StatusCode::OK, content.unwrap_or_default())
        }
        (&Method::PUT, REPORT_PATH) => receive(person, body, shared).await,
        (&Method::GET, REPORTS_PATH) if person.reader => {
            let query = parts.uri.query().and_then(|q| q.strip_prefix("from="));
            match query.and_then(Day::parse) {
                Some(first) => send_all(first, shared).await,
                None => reply(StatusCode::BAD_REQUEST, Vec::new()),
            }
        }
        (&Method::GET, REPORTS_PATH) => refuse(StatusCode::FORBIDDEN, body).await,
        _ => refuse(StatusCode::NOT_FOUND, body).await,
    }
}

async fn receive(person: Person, body: Incoming, shared: Arc<Shared>) -> Outgoing {
    if body.size_hint().lower() > MAX_BYTES {
        return refuse(StatusCode::PAYLOAD_TOO_LARGE, body).await;
    }
    let Ok(_upload) = shared.uploads.acquire().await else {
        return reply(StatusCode::SERVICE_UNAVAILABLE, Vec::new());
    };
    let content = match Limited::new(body, MAX_BYTES as usize).collect().await {
        Ok(content) => content.to_bytes(),
        Err(error) if error.is::<LengthLimitError>() => {
            return reply(StatusCode::PAYLOAD_TOO_LARGE, Vec::new());
        }
        Err(_) => return reply(StatusCode::BAD_REQUEST, Vec::new()),
    };
    let stored = {
        let shared = shared.clone();
        spawn_blocking(move || {
            let report = Report::parse(&content)?;
            let _one = shared
                .writing
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            Some(shared.data.store(&person, report, MAX_COMPUTERS))
        })
        .await
    };
    let status = match stored {
        Ok(Some(Ok(()))) => StatusCode::NO_CONTENT,
        Ok(None) => StatusCode::BAD_REQUEST,
        Ok(Some(Err(StoreFailure::Full))) => StatusCode::INSUFFICIENT_STORAGE,
        Ok(Some(Err(StoreFailure::Storage))) | Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    reply(status, Vec::new())
}

async fn send_all(first: Day, shared: Arc<Shared>) -> Outgoing {
    let Ok(read) = shared.reads.clone().acquire_owned().await else {
        return reply(StatusCode::SERVICE_UNAVAILABLE, Vec::new());
    };
    let folder = shared.data.reports();
    let (lines, receiver) = mpsc::channel(1);
    spawn_blocking(move || {
        let _read = read;
        let Ok(ids) = report_ids(&folder) else {
            return;
        };
        for id in ids {
            let report = Report::read(&folder, id).map(|mut report| {
                report.rows.retain(|row| row.day >= first);
                report
            });
            // A damaged report becomes `null`, which the reader counts.
            let Ok(mut line) = serde_json::to_vec(&report) else {
                return;
            };
            line.push(b'\n');
            if lines.blocking_send(Line::Report(line.into())).is_err() {
                return;
            }
        }
        let _ = lines.blocking_send(Line::End);
    });
    Response::new(Either::Right(Lines(receiver)))
}
