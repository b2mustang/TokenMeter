use super::{CollectionState, CollectorStatus};
use crate::storage::{Coverage, Provider, Store, StoreError};
use rusqlite::{TransactionBehavior, params};
use uuid::Uuid;

/// An adapter-defined model/revision/quantization code or an explicitly
/// chosen project alias. Never derive a label from a path or conversation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegistryLabel(String);

impl RegistryLabel {
    pub fn new(value: &str) -> Result<Self, StoreError> {
        if value.len() > 80
            || !value
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return Err(StoreError::Invalid);
        }
        Ok(Self(value.to_owned()))
    }

    /// A model name as a local runtime reports it, such as `publisher/model`.
    /// At most three label segments, so absolute and traversing paths never fit.
    pub fn model(value: &str) -> Result<Self, StoreError> {
        if value.len() > 80 || value.split('/').count() > 3 {
            return Err(StoreError::Invalid);
        }
        for segment in value.split('/') {
            Self::new(segment)?;
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl CollectionState {
    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Partial => "partial",
            Self::Stale => "stale",
            Self::NotConfigured => "not_configured",
            Self::Unsupported => "unsupported",
            Self::PermissionDenied => "permission_denied",
            Self::RateLimited => "rate_limited",
            Self::Offline => "offline",
            Self::Error => "error",
        }
    }
}

impl Store {
    /// Return the one model identity for this exact provider/name/revision/
    /// quantization tuple. Unknown revision and quantization remain NULL.
    pub fn register_model(
        &mut self,
        provider: Provider,
        name: &RegistryLabel,
        revision: Option<&RegistryLabel>,
        quantization: Option<&RegistryLabel>,
    ) -> Result<Uuid, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let revision = revision.map(|v| v.0.as_str());
        let quantization = quantization.map(|v| v.0.as_str());
        // The separator is excluded from labels; an empty segment means unknown.
        let key = format!(
            "{}|{}|{}",
            name.0,
            revision.unwrap_or(""),
            quantization.unwrap_or("")
        );
        tx.execute(
            "INSERT INTO models(model_id,provider_id,model_key,display_name,revision,quantization)
                    VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(provider_id,model_key) DO NOTHING",
            params![
                Uuid::new_v4().to_string(),
                provider.key(),
                key,
                name.0,
                revision,
                quantization
            ],
        )?;
        let id: String = tx.query_row(
            "SELECT model_id FROM models WHERE provider_id=?1 AND model_key=?2",
            params![provider.key(), key],
            |row| row.get(0),
        )?;
        let model = Uuid::parse_str(&id).map_err(|_| StoreError::Schema)?;
        tx.commit()?;
        Ok(model)
    }

    /// The caller supplies an opt-in project ID. Equal aliases alone are
    /// insufficient evidence that two projects refer to the same project.
    pub fn register_project(
        &mut self,
        id: Uuid,
        alias: &RegistryLabel,
        at_ms: i64,
    ) -> Result<(), StoreError> {
        let changed = self.conn.execute("INSERT INTO projects(project_id,alias,created_at_ms) VALUES (?1,?2,?3)
                ON CONFLICT(project_id) DO UPDATE SET alias=excluded.alias WHERE projects.alias=excluded.alias",
            params![id.to_string(),alias.0,at_ms])?;
        if changed == 0 {
            return Err(StoreError::Conflict);
        }
        Ok(())
    }

    /// Record a scoped capability transition using only bounded status codes.
    /// Keep the most recent successful attempt across failures, and reject an
    /// out-of-order update. Quota freshness is read against this same row.
    pub fn set_collector_status(
        &mut self,
        source: Uuid,
        scope: Uuid,
        coverage: Coverage,
        status: CollectorStatus,
    ) -> Result<(), StoreError> {
        if status
            .last_success_ms
            .zip(status.last_attempt_ms)
            .is_some_and(|(success, attempt)| success > attempt)
            || status
                .retry_at_ms
                .zip(status.last_attempt_ms)
                .is_some_and(|(retry, attempt)| retry < attempt)
        {
            return Err(StoreError::Invalid);
        }
        let (kind, capability) = match coverage {
            Coverage::RequestEvents => ("request_events", "usage"),
            Coverage::AccountSummary => ("account_summary", "account_summary"),
            Coverage::Quota => ("quota", "quota"),
            Coverage::Telemetry => ("telemetry", "telemetry"),
        };
        let changed = self.conn.execute(
            "INSERT INTO collector_state(source_id,capability,state,last_attempt_ms,last_success_ms,next_retry_ms)
             SELECT s.source_id, ?1, ?2, ?3, ?4, ?5 FROM collection_sources s
             WHERE s.source_id=?6 AND s.scope_id=?7 AND s.coverage_kind=?8
             ON CONFLICT(source_id,capability) DO UPDATE SET state=excluded.state,
                 last_attempt_ms=excluded.last_attempt_ms,
                 last_success_ms=COALESCE(excluded.last_success_ms,collector_state.last_success_ms),
                 next_retry_ms=excluded.next_retry_ms
             WHERE (collector_state.last_attempt_ms IS NULL OR excluded.last_attempt_ms>=collector_state.last_attempt_ms)
               AND (excluded.last_success_ms IS NULL OR collector_state.last_success_ms IS NULL
                    OR excluded.last_success_ms>=collector_state.last_success_ms)",
            params![capability, status.state.key(), status.last_attempt_ms, status.last_success_ms, status.retry_at_ms,
                source.to_string(), scope.to_string(), kind],
        )?;
        if changed == 0 {
            return Err(StoreError::Conflict);
        }
        Ok(())
    }
}
