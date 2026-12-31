//! In front of a model server that several people in a closed network use. It
//! runs on the same computer as the model server and passes on nothing but the
//! use of models.
use std::net::SocketAddr;
use std::sync::Arc;

use hyper::Method;
use tokenmeter_core::storage::Provider;
use tokio::sync::mpsc;
use tokio_rustls::TlsAcceptor;

use crate::observe::Protocol;
use crate::record::ObservedRequest;
use crate::server::{Access, Gateway, GatewayError, Transport};

/// Knows which key belongs to which person.
pub trait People: Send + Sync + 'static {
    /// The person whose key this is, if it is one.
    fn person(&self, key: &[u8]) -> Option<[u8; 16]>;
}

pub struct SharedConfig {
    pub provider: Provider,
    pub listen: SocketAddr,
    /// The model server. Must be a loopback address, so that nobody can use it
    /// around the gateway without being on this computer.
    pub upstream: SocketAddr,
    pub people: Arc<dyn People>,
    /// None sends keys, prompts and replies through the network unprotected. That
    /// has to be the administrator's explicit choice.
    pub tls: Option<TlsAcceptor>,
}

impl Gateway {
    pub async fn start_shared(
        config: SharedConfig,
        observed: mpsc::Sender<ObservedRequest>,
    ) -> Result<Self, GatewayError> {
        let transport = config.tls.map_or(Transport::Plain, Transport::Tls);
        let access = Access::People(config.people);
        let (provider, upstream) = (config.provider, config.upstream);
        Self::listen(
            config.listen,
            provider,
            upstream,
            access,
            observed,
            transport,
        )
        .await
    }
}

/// Using and listing models. Everything else, such as deleting or loading one,
/// stays with the administrator of the model server.
pub(crate) fn is_use(provider: Provider, method: &Method, path: &str) -> bool {
    let lists: &[&str] = match provider {
        Provider::Ollama => &["/", "/api/tags", "/api/version", "/api/ps", "/v1/models"],
        _ => &["/api/v0/models", "/api/v1/models", "/v1/models"],
    };
    let uses: &[&str] = match provider {
        Provider::Ollama => &[
            "/api/show",
            "/api/embed",
            "/api/embeddings",
            "/v1/embeddings",
        ],
        _ => &["/api/v0/embeddings", "/v1/embeddings"],
    };
    match *method {
        Method::GET | Method::HEAD => lists.contains(&path),
        Method::POST => Protocol::for_path(provider, path).is_some() || uses.contains(&path),
        _ => false,
    }
}
