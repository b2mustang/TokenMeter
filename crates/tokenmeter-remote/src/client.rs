//! Sends reports and reads those of others. Every call blocks, so call it on a
//! thread that may wait.
use std::io;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::{Method, Request, Response, StatusCode, header};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use tokenmeter_report::{Collection, Day, Folder, LONGEST_NAME, MAX_BYTES, Report, is_label};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use tokio_rustls::rustls::crypto::{CryptoProvider, aws_lc_rs, verify_tls13_signature};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, Error, SignatureScheme, version,
};

use crate::connection::{Connection, Fingerprint};

pub const PERSON_PATH: &str = "/v1/person";
pub const REPORT_PATH: &str = "/v1/report";
/// Takes the first day as `?from=2026-12-31`.
pub const REPORTS_PATH: &str = "/v1/reports";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const SEND_TIMEOUT: Duration = Duration::from_secs(60);
const READ_TIMEOUT: Duration = Duration::from_secs(120);

/// Who the server says a key belongs to.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Identity {
    pub name: String,
    /// Whether this person may read the reports of everyone.
    pub reader: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RemoteError {
    Unreachable,
    /// Something else answers there. It has not received the key.
    Certificate,
    /// The key is not valid, or not for this.
    Refused,
    /// The server gave an answer that this version does not understand.
    Answer,
}

/// Accepts one certificate and no other. The company's own network has no
/// authority that every computer already trusts, and this needs none. The dates
/// in the certificate do not matter, because only the code vouches for it.
#[derive(Debug)]
struct Pinned {
    certificate: Fingerprint,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if Fingerprint::of(certificate) != self.certificate {
            let reason = CertificateError::ApplicationVerificationFailure;
            return Err(Error::InvalidCertificate(reason));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _certificate: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("only TLS 1.3 is used".into()))
    }

    /// Proves that the server has the private key of the certificate. Without
    /// this, a copy of the public certificate would be enough to pose as it.
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signature, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        let algorithms = &self.provider.signature_verification_algorithms;
        algorithms.supported_schemes()
    }
}

/// The same on both sides. It includes a key exchange that is also meant to
/// withstand quantum computers.
pub fn cryptography() -> CryptoProvider {
    aws_lc_rs::default_provider()
}

fn tls(certificate: Fingerprint) -> Result<ClientConfig, Error> {
    let provider = Arc::new(cryptography());
    let pinned = Pinned {
        certificate,
        provider: provider.clone(),
    };
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(pinned))
        .with_no_client_auth();
    // The name would cross the network readably, and the server does not need it.
    config.enable_sni = false;
    Ok(config)
}

fn handshake_error(error: &io::Error) -> RemoteError {
    let error = error.get_ref().and_then(|e| e.downcast_ref::<Error>());
    match error {
        Some(Error::InvalidCertificate(_)) => RemoteError::Certificate,
        _ => RemoteError::Unreachable,
    }
}

/// Run on a thread of its own, because the caller can already be part of another
/// asynchronous runtime.
fn run<T: Send>(
    limit: Duration,
    work: impl Future<Output = Result<T, RemoteError>> + Send,
) -> Result<T, RemoteError> {
    let work = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let runtime = runtime.map_err(|_| RemoteError::Unreachable)?;
        let limited = async { tokio::time::timeout(limit, work).await };
        runtime
            .block_on(limited)
            .unwrap_or(Err(RemoteError::Unreachable))
    };
    std::thread::scope(|scope| scope.spawn(work).join()).unwrap_or(Err(RemoteError::Unreachable))
}

pub struct Client(Connection);

impl Client {
    pub fn new(connection: Connection) -> Self {
        Self(connection)
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Vec<u8>,
    ) -> Result<Response<Incoming>, RemoteError> {
        let Connection {
            address,
            certificate,
            key,
        } = &self.0;
        let connect = async {
            let stream = TcpStream::connect((address.host(), address.port())).await;
            let stream = stream.map_err(|_| RemoteError::Unreachable)?;
            let config = tls(*certificate).map_err(|_| RemoteError::Unreachable)?;
            let name = ServerName::try_from("tokenmeter.invalid").expect("a valid name");
            let connector = TlsConnector::from(Arc::new(config));
            let stream = connector.connect(name, stream).await;
            stream.map_err(|error| handshake_error(&error))
        };
        let stream = tokio::time::timeout(CONNECT_TIMEOUT, connect).await;
        let stream = TokioIo::new(stream.unwrap_or(Err(RemoteError::Unreachable))?);
        let connected = hyper::client::conn::http1::handshake(stream).await;
        let (mut sender, connection) = connected.map_err(|_| RemoteError::Unreachable)?;
        tokio::spawn(connection);
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, address.to_string())
            .header(header::AUTHORIZATION, format!("Bearer {}", key.expose()))
            .body(Full::new(Bytes::from(body)))
            .map_err(|_| RemoteError::Answer)?;
        let response = sender.send_request(request).await;
        let response = response.map_err(|_| RemoteError::Unreachable)?;
        match response.status() {
            StatusCode::OK | StatusCode::NO_CONTENT => Ok(response),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RemoteError::Refused),
            _ => Err(RemoteError::Answer),
        }
    }

    /// Ask whose key this is. It also proves that the code works.
    pub fn identity(&self) -> Result<Identity, RemoteError> {
        run(SEND_TIMEOUT, async {
            let response = self.request(Method::GET, PERSON_PATH, Vec::new()).await?;
            let body = Limited::new(response.into_body(), 4096).collect().await;
            let body = body.map_err(|_| RemoteError::Answer)?.to_bytes();
            let identity: Option<Identity> = serde_json::from_slice(&body).ok();
            identity
                .filter(|identity| is_label(&identity.name, LONGEST_NAME))
                .ok_or(RemoteError::Answer)
        })
    }

    /// Replace this installation's report on the server.
    pub fn send(&self, report: &Report) -> Result<(), RemoteError> {
        let content = serde_json::to_vec(report).map_err(|_| RemoteError::Answer)?;
        run(SEND_TIMEOUT, async {
            self.request(Method::PUT, REPORT_PATH, content).await?;
            Ok(())
        })
    }

    /// Add up the reports of everyone from the given day on.
    pub fn read(&self, first: Day) -> Result<Folder, RemoteError> {
        run(READ_TIMEOUT, async {
            let path = format!("{REPORTS_PATH}?from={first}");
            let mut body = self
                .request(Method::GET, &path, Vec::new())
                .await?
                .into_body();
            let mut collection = Collection::new(first);
            // One report in each line, so only one is ever held as text.
            let mut line = Vec::new();
            while let Some(frame) = body.frame().await {
                let frame = frame.map_err(|_| RemoteError::Unreachable)?;
                let Some(data) = frame.data_ref() else {
                    continue;
                };
                for part in data.split_inclusive(|b| *b == b'\n') {
                    line.extend_from_slice(part);
                    if line.len() as u64 > MAX_BYTES + 1 {
                        return Err(RemoteError::Answer);
                    }
                    if line.pop_if(|b| *b == b'\n').is_some() {
                        collection.add(Report::parse(&line));
                        line.clear();
                    }
                }
            }
            match line.is_empty() {
                true => Ok(collection.finish()),
                false => Err(RemoteError::Answer),
            }
        })
    }
}
