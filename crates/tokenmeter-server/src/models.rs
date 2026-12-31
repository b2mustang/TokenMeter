//! Counts what each person uses on the company's own model server. Requests pass
//! through unchanged. Only counters, the model name and the time are kept.
use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokenmeter_core::storage::Provider;
use tokenmeter_core::usage::UsageQuality;
use tokenmeter_core::usage_store::Outcome;
use tokenmeter_gateway::{Gateway, GatewayError, ObservedRequest, People, SharedConfig};
use tokenmeter_remote::Key;
use tokenmeter_report::{Count, Counts, Day, MAX_DAYS, Row, Source, is_model, merge};
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, block_in_place};
use tokio::time::{MissedTickBehavior, interval};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::{ServerConfig, version};
use uuid::Uuid;

use crate::data::{Data, ModelProvider, ModelSettings, Protection, ServerError, now_ms};

/// A crash loses at most the counts of this time.
const SAVE_EVERY: Duration = Duration::from_secs(5);
const QUEUE: usize = 1024;
const DAY_MS: i64 = 86_400_000;

struct Keys(Data);

impl People for Keys {
    fn person(&self, key: &[u8]) -> Option<[u8; 16]> {
        // Only text in the form of a key is worth a look at the list.
        let key = Key::parse(std::str::from_utf8(key).ok()?)?;
        self.0.person_with_model_key(&key).map(Uuid::into_bytes)
    }
}

fn tls(certificate: &Path, private_key: &Path) -> Result<TlsAcceptor, ServerError> {
    let invalid = |_| ServerError::InvalidCertificate;
    let chain = CertificateDer::pem_file_iter(certificate).map_err(invalid)?;
    let chain: Vec<_> = chain.collect::<Result<_, _>>().map_err(invalid)?;
    let key = PrivateKeyDer::from_pem_file(private_key).map_err(invalid)?;
    let provider = Arc::new(tokenmeter_remote::cryptography());
    let config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&version::TLS13])
        .map(|builder| builder.with_no_client_auth())
        .and_then(|builder| builder.with_single_cert(chain, key));
    let config = config.map_err(|_| ServerError::InvalidCertificate)?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// None if the administrator chose no protection.
pub(crate) fn protection(settings: &ModelSettings) -> Result<Option<TlsAcceptor>, ServerError> {
    match &settings.protection {
        Protection::Certificate {
            certificate,
            private_key,
        } => tls(certificate, private_key).map(Some),
        Protection::None => Ok(None),
    }
}

/// One request as a row of a report. It means the same as on a desktop.
fn row(request: &ObservedRequest) -> Option<Row> {
    let usage = request.usage()?;
    let count = |known: Option<i64>| Count {
        known: known.and_then(|n| u64::try_from(n).ok()),
        unknown_requests: u64::from(known.is_none()),
    };
    let incomplete = request.outcome != Outcome::Complete || usage.quality == UsageQuality::Partial;
    let model = request.model.as_ref().map(|model| {
        let name = model.name.as_str();
        match &model.revision {
            Some(revision) => format!("{name}:{}", revision.as_str()),
            None => name.to_owned(),
        }
    });
    Some(Row {
        day: Day::of(request.ended_at_ms)?,
        source: match request.provider {
            Provider::Ollama => Source::Ollama,
            Provider::LmStudio => Source::LmStudio,
            Provider::ClaudeCode | Provider::Codex => return None,
        },
        model: model.filter(|model| is_model(model)),
        task: None,
        counts: Counts {
            requests: 1,
            incomplete: u64::from(incomplete),
            excluded: 0,
            input: count(usage.counts.input_total),
            output: count(usage.counts.output_total),
            cache_read: count(usage.counts.cache_read),
            cache_write: count(usage.counts.cache_write),
            reasoning: count(usage.counts.reasoning),
            total: count(usage.counts.normalized_total),
            list_cost: None,
        },
    })
}

/// The counts of everyone who used the model server since it was started.
struct Usage {
    data: Data,
    people: BTreeMap<Uuid, Vec<Row>>,
    unsaved: BTreeSet<Uuid>,
}

impl Usage {
    fn add(&mut self, request: &ObservedRequest) -> Result<(), ServerError> {
        let Some((person, row)) = request.person.map(Uuid::from_bytes).zip(row(request)) else {
            return Ok(());
        };
        if !self.people.contains_key(&person) {
            let before = self.data.model_rows(person)?;
            self.people.insert(person, before);
        }
        self.people.entry(person).or_default().push(row);
        self.unsaved.insert(person);
        Ok(())
    }

    /// Whatever cannot be written now is tried again with the next call.
    fn save(&mut self) {
        let oldest = Day::of(now_ms() - (MAX_DAYS - 1) * DAY_MS);
        for person in std::mem::take(&mut self.unsaved) {
            let Some(rows) = self.people.get_mut(&person) else {
                continue;
            };
            let recent = std::mem::take(rows).into_iter();
            let recent = recent.filter(|row| Some(row.day) >= oldest);
            *rows = merge(recent, |row| (row.day, row.source, row.model.clone()));
            if let Err(error) = self.data.store_model_rows(person, rows) {
                eprintln!("Counts of the model server could not be saved. {error}");
                self.unsaved.insert(person);
            }
        }
    }
}

async fn count(mut observed: mpsc::Receiver<ObservedRequest>, mut usage: Usage) {
    let mut save = interval(SAVE_EVERY);
    save.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            request = observed.recv() => {
                let Some(request) = request else { break };
                if let Err(error) = block_in_place(|| usage.add(&request)) {
                    eprintln!("A request to the model server could not be counted. {error}");
                }
            }
            _ = save.tick() => block_in_place(|| usage.save()),
        }
    }
    block_in_place(|| usage.save());
}

/// The running gateway in front of the model server.
pub struct ModelServer {
    gateway: Gateway,
    counting: JoinHandle<()>,
}

impl ModelServer {
    /// Needs a runtime with several threads, because it writes files.
    pub async fn start(data: Data, settings: &ModelSettings) -> Result<Self, ServerError> {
        let tls = protection(settings)?;
        let config = SharedConfig {
            provider: match settings.provider {
                ModelProvider::Ollama => Provider::Ollama,
                ModelProvider::LmStudio => Provider::LmStudio,
            },
            listen: settings.listen,
            upstream: SocketAddr::from((Ipv4Addr::LOCALHOST, settings.model_port)),
            people: Arc::new(Keys(data.clone())),
            tls,
        };
        let (sender, observed) = mpsc::channel(QUEUE);
        let gateway = Gateway::start_shared(config, sender).await;
        let gateway = gateway.map_err(|error| match error {
            GatewayError::Random => ServerError::Random,
            _ => ServerError::PortUnavailable,
        })?;
        let usage = Usage {
            data,
            people: BTreeMap::new(),
            unsaved: BTreeSet::new(),
        };
        let counting = tokio::spawn(count(observed, usage));
        Ok(Self { gateway, counting })
    }

    pub fn address(&self) -> SocketAddr {
        self.gateway.address()
    }

    /// Stop, and wait until every count is saved.
    pub async fn stop(self) {
        let lost = self.gateway.status().lost;
        if lost > 0 {
            eprintln!("Requests to the model server that were not counted: {lost}");
        }
        self.gateway.stop().await;
        let _ = self.counting.await;
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tokenmeter_core::usage::{ReportedUsage, UsageDurations};

    use super::*;

    #[test]
    fn counts_wait_until_they_can_be_saved_and_old_days_go() {
        let root = std::env::temp_dir().join(format!("tm-usage-{}", Uuid::new_v4()));
        let listen = SocketAddr::from((Ipv4Addr::LOCALHOST, 1));
        let mut data = Data::create(&root, "127.0.0.1", listen).unwrap();
        data.set_models(Some(ModelSettings {
            provider: ModelProvider::Ollama,
            listen,
            model_port: 2,
            protection: Protection::None,
        }))
        .unwrap();
        let key = data.add_model_key("Dana Example").unwrap();
        let person = data.person_with_model_key(&key).unwrap();
        let mut usage = Usage {
            data: data.clone(),
            people: BTreeMap::new(),
            unsaved: BTreeSet::new(),
        };
        let request = |days: i64, input| ObservedRequest {
            id: [0; 32],
            person: Some(person.into_bytes()),
            provider: Provider::Ollama,
            ended_at_ms: now_ms() - days * DAY_MS,
            outcome: Outcome::Complete,
            model: None,
            reported: ReportedUsage {
                input,
                ..ReportedUsage::default()
            },
            durations: UsageDurations::default(),
        };
        usage.add(&request(0, Some(5))).unwrap();
        usage.add(&request(0, None)).unwrap();
        usage.add(&request(MAX_DAYS, Some(7))).unwrap();

        let moved = root.join("moved");
        fs::rename(data.reports(), &moved).unwrap();
        usage.save();
        assert_eq!(usage.unsaved.len(), 1);
        fs::rename(&moved, data.reports()).unwrap();
        usage.save();
        assert!(usage.unsaved.is_empty());
        let rows = data.model_rows(person).unwrap();
        assert_eq!(rows.len(), 1);
        let counts = &rows[0].counts;
        assert_eq!((counts.requests, counts.incomplete), (2, 2));
        let input = (counts.input.known, counts.input.unknown_requests);
        assert_eq!(input, (Some(5), 1));
        fs::remove_dir_all(root).unwrap();
    }
}
