//! Observed requests and their atomic commit to the usage store.
use tokenmeter_core::storage::{
    Coverage, Provider, SourceKind, SourceRegistration, Store, StoreError, scoped_identity,
};
use tokenmeter_core::usage::{NormalizedUsage, ReportedUsage, UsageDurations, normalize};
use tokenmeter_core::usage_store::{
    EventKind, IngestBatch, Outcome, Overlap, SourceIdentity, StreamCheckpoint, UsageObservation,
};

use crate::observe::{ModelName, semantics};

pub const ADAPTER_VERSION: u32 = 1;
const MAX_BATCH: usize = 1024;

/// One request that reached the runtime through the gateway.
#[derive(Clone, Debug)]
pub struct ObservedRequest {
    /// Random, assigned by the gateway. Neither runtime documents a request ID
    /// that is unique across its endpoints.
    pub id: [u8; 32],
    /// Whose key it had, if the gateway serves several people.
    pub person: Option<[u8; 16]>,
    pub provider: Provider,
    pub ended_at_ms: i64,
    pub outcome: Outcome,
    pub model: Option<ModelName>,
    pub reported: ReportedUsage,
    pub durations: UsageDurations,
}

impl ObservedRequest {
    /// The counts in the form that every source shares. None if they contradict
    /// each other, which the gateway already treats as not reported.
    pub fn usage(&self) -> Option<NormalizedUsage> {
        normalize(semantics(self.provider), self.reported).ok()
    }
}

/// Commit requests observed for one consented gateway source. Repeating a batch
/// after an uncertain result adds nothing.
pub fn store_requests(
    store: &mut Store,
    source: &SourceRegistration,
    identity_key: &[u8; 32],
    received_at_ms: i64,
    requests: &[ObservedRequest],
) -> Result<(), StoreError> {
    if source.kind != SourceKind::Gateway
        || source.coverage != Coverage::RequestEvents
        || source.adapter_version != ADAPTER_VERSION
        || requests.iter().any(|r| r.provider != source.provider)
    {
        return Err(StoreError::Invalid);
    }
    store.require_source(source)?;
    let stream = scoped_identity(identity_key, source.id, &[b"gateway-stream-v1"]);
    for batch in requests.chunks(MAX_BATCH) {
        let old = store.cursor(source.id, &stream)?;
        // The stream has no file. Its offset counts committed requests.
        let mut offset = old.as_ref().map_or(0, |c| c.checkpoint.committed_offset);
        let mut observations = Vec::with_capacity(batch.len());
        for request in batch {
            offset = offset.checked_add(1).ok_or(StoreError::Invalid)?;
            let model = match &request.model {
                Some(model) => Some(store.register_model(
                    source.provider,
                    &model.name,
                    model.revision.as_ref(),
                    None,
                )?),
                None => None,
            };
            let fields: &[&[u8]] = &[b"gateway-request-v1", &request.id];
            observations.push(UsageObservation {
                identity: SourceIdentity::Native(scoped_identity(identity_key, source.id, fields)),
                record_end_offset: offset,
                logical_alias: None,
                coverage: Overlap::Authoritative,
                kind: EventKind::Request,
                outcome: request.outcome,
                model,
                project: None,
                event_at_ms: Some(request.ended_at_ms),
                observed_at_ms: request.ended_at_ms,
                reported: request.reported,
                semantics: semantics(source.provider),
                durations: request.durations,
            });
        }
        store.ingest(&IngestBatch {
            source: source.id,
            stream,
            expected_version: old.as_ref().map_or(0, |c| c.state_version),
            next: StreamCheckpoint {
                committed_offset: offset,
                parser_version: ADAPTER_VERSION,
                ..Default::default()
            },
            committed_at_ms: received_at_ms,
            observations,
        })?;
    }
    Ok(())
}
