//! Per-source allowance observations. Receipt time is independent of provider time.
use crate::storage::{Store, StoreError};
use rusqlite::{OptionalExtension, TransactionBehavior, named_params, params};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuotaUnit {
    Percent,
    Tokens,
    Requests,
    Credits,
    Custom(QuotaKey),
}
impl QuotaUnit {
    fn key(&self) -> &'static str {
        match self {
            Self::Percent => "percent",
            Self::Tokens => "tokens",
            Self::Requests => "requests",
            Self::Credits => "credits",
            Self::Custom(_) => "custom",
        }
    }
    fn label(&self) -> Option<&str> {
        match self {
            Self::Custom(name) => Some(&name.0),
            _ => None,
        }
    }
    fn parse(key: &str, label: Option<String>) -> Result<Self, StoreError> {
        match key {
            "percent" => Ok(Self::Percent),
            "tokens" => Ok(Self::Tokens),
            "requests" => Ok(Self::Requests),
            "credits" => Ok(Self::Credits),
            "custom" => Ok(Self::Custom(QuotaKey::new(
                label.as_deref().ok_or(StoreError::Invalid)?,
            )?)),
            _ => Err(StoreError::Invalid),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attribution {
    Verified,
    UserConfirmed,
    Unknown,
}
impl Attribution {
    fn key(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::UserConfirmed => "user_confirmed",
            Self::Unknown => "unknown",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Available,
    Partial,
    Unavailable,
}
impl Availability {
    fn key(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Partial => "partial",
            Self::Unavailable => "unavailable",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaKey(String);
impl QuotaKey {
    /// Adapter-defined schema identifier for a metric/window, never a user label.
    pub fn new(value: &str) -> Result<Self, StoreError> {
        if value.is_empty()
            || value.len() > 48
            || !value
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err(StoreError::Invalid);
        }
        Ok(Self(value.to_owned()))
    }
}
#[derive(Clone, Debug)]
pub struct QuotaQuery {
    pub source: Uuid,
    pub scope: Uuid,
    pub metric: QuotaKey,
    pub window: QuotaKey,
    pub model: Option<Uuid>,
}
#[derive(Clone, Debug)]
pub struct QuotaSnapshot {
    pub query: QuotaQuery,
    pub identity: [u8; 32],
    pub unit: QuotaUnit,
    pub scale: u8,
    pub total: Option<i64>,
    pub used: Option<i64>,
    pub remaining: Option<i64>,
    pub duration_ms: Option<i64>,
    pub window_start_ms: Option<i64>,
    pub reset_at_ms: Option<i64>,
    pub received_at_ms: i64,
    pub provider_measured_at_ms: Option<i64>,
    pub fresh_until_ms: Option<i64>,
    pub availability: Availability,
    pub attribution: Attribution,
}
#[derive(Debug)]
pub struct QuotaView {
    pub unit: QuotaUnit,
    pub scale: u8,
    pub total: Option<i64>,
    pub used: Option<i64>,
    pub remaining: Option<i64>,
    pub reset_at_ms: Option<i64>,
    pub received_at_ms: i64,
    pub last_distinct_at_ms: i64,
    pub provider_measured_at_ms: Option<i64>,
    pub manual: bool,
    pub attribution: Attribution,
    pub availability: Availability,
    pub stale: bool,
    /// Historical evidence only. Present on a failed observation if an earlier
    /// reading can be attributed to the same source, account and window.
    pub last_known: Option<LastKnownQuota>,
}

#[derive(Debug)]
pub struct LastKnownQuota {
    pub total: Option<i64>,
    pub used: Option<i64>,
    pub remaining: Option<i64>,
    pub reset_at_ms: Option<i64>,
    pub received_at_ms: i64,
    pub last_distinct_at_ms: i64,
    pub provider_measured_at_ms: Option<i64>,
    pub availability: Availability,
}
impl QuotaView {
    pub fn is_verified_live(&self) -> bool {
        !self.manual
            && !self.stale
            && self.availability == Availability::Available
            && self.attribution == Attribution::Verified
    }
}
impl Store {
    pub fn store_quota(&mut self, s: &QuotaSnapshot) -> Result<(), StoreError> {
        self.store_quotas(std::slice::from_ref(s))
    }

    /// Commit every window in a collector batch in one transaction.
    pub fn store_quotas(&mut self, snapshots: &[QuotaSnapshot]) -> Result<(), StoreError> {
        if snapshots.len() > 1024 {
            return Err(StoreError::Invalid);
        }
        if snapshots.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for snapshot in snapshots {
            Self::write_quota(&tx, snapshot)?;
        }
        tx.commit()?;
        Ok(())
    }

    fn write_quota(tx: &rusqlite::Transaction<'_>, s: &QuotaSnapshot) -> Result<(), StoreError> {
        let q = &s.query;
        if s.provider_measured_at_ms
            .is_some_and(|t| t > s.received_at_ms)
        {
            return Err(StoreError::Invalid);
        }
        let source = q.source.to_string();
        let scope = q.scope.to_string();
        let model = q.model.map(|id| id.to_string());
        let dimension = model.as_deref().unwrap_or("total");
        let scoped: Option<(String,String)>=tx.query_row("SELECT s.source_kind,a.kind FROM collection_sources s JOIN account_scopes a USING(scope_id) WHERE s.source_id=? AND s.scope_id=? AND s.enabled=1 AND s.coverage_kind='quota'",params![source,scope],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let (kind, scope_kind) = scoped.ok_or(StoreError::Invalid)?;
        if s.attribution == Attribution::Verified && scope_kind == "unknown_isolated" {
            return Err(StoreError::Invalid);
        }
        let mode = if kind == "manual" {
            "manual"
        } else {
            "automatic"
        };
        // Compare all provider data, independent of receipt time, freshness,
        // or an adapter's transition identifier. A repeated callback may only
        // advance receipt time. An older transition cannot refresh the latest.
        let mut stmt=tx.prepare("SELECT snapshot_id,received_at_ms,provider_measured_at_ms,
              unit=:unit AND unit_label IS :label AND scale=:scale AND total_value IS :total AND used_value IS :used AND remaining_value IS :remaining
              AND reset_at_ms IS :reset AND window_start_ms IS :start AND window_duration_ms IS :duration
              AND status=:status AND account_attribution=:attribution AND provider_measured_at_ms IS :measured AS same,
              source_snapshot_digest=:digest AS replay,last_distinct_at_ms,fresh_until_ms,status,account_attribution
            FROM quota_snapshots WHERE rowid IN (
                SELECT rowid FROM (SELECT rowid FROM quota_snapshots WHERE source_id=:source AND scope_id=:scope AND metric_key=:metric AND window_key=:window AND dimension_key=:dimension ORDER BY received_at_ms DESC,rowid DESC LIMIT 1)
                UNION SELECT rowid FROM quota_snapshots WHERE source_id=:source AND window_key=:window AND dimension_key=:dimension AND metric_key=:metric AND source_snapshot_digest=:digest
                UNION SELECT rowid FROM (SELECT rowid FROM quota_snapshots WHERE source_id=:source AND scope_id=:scope
                   AND metric_key=:metric AND window_key=:window AND dimension_key=:dimension AND :status<>'unavailable'
                   AND (status<>'unavailable' OR account_attribution<>:attribution OR unit<>:unit OR unit_label IS NOT :label OR scale<>:scale
                     OR (window_start_ms IS NOT NULL AND :start IS NOT NULL AND window_start_ms<>:start)
                     OR (reset_at_ms IS NOT NULL AND :reset IS NOT NULL AND reset_at_ms<>:reset))
                   ORDER BY received_at_ms DESC,rowid DESC LIMIT 1))
            ORDER BY received_at_ms DESC,rowid DESC")?;
        let mut rows=stmt.query(named_params!{":unit":s.unit.key(),":label":s.unit.label(),":scale":s.scale,":total":s.total,":used":s.used,":remaining":s.remaining,":reset":s.reset_at_ms,":start":s.window_start_ms,":duration":s.duration_ms,":status":s.availability.key(),":attribution":s.attribution.key(),":measured":s.provider_measured_at_ms,":digest":s.identity,":source":source,":scope":scope,":metric":q.metric.0,":window":q.window.0,":dimension":dimension})?;
        let mut latest = None;
        let mut replay = None;
        let mut distinct = s.received_at_ms;
        let mut expiry = s.fresh_until_ms;
        let mut check_recovery = false;
        let mut last_measurement = None;
        while let Some(row) = rows.next()? {
            let same: bool = row.get(3)?;
            if latest.is_none() {
                latest = Some((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ));
                if same {
                    distinct = row.get(5)?;
                    expiry = row.get(6)?;
                }
                check_recovery = s.availability != Availability::Unavailable
                    && row.get::<_, String>(7)? == "unavailable"
                    && row.get::<_, String>(8)? == s.attribution.key();
            } else if check_recovery {
                // A credential-free callback may repeat cached values after an outage.
                // The failed attempt cannot supply a new provider measurement time.
                if row.get::<_, String>(7)? != "unavailable"
                    && row.get::<_, String>(8)? == s.attribution.key()
                {
                    last_measurement = row.get::<_, Option<i64>>(2)?;
                    if same {
                        distinct = row.get(5)?;
                        expiry = row.get(6)?;
                    }
                }
                check_recovery = false;
            }
            if row.get::<_, bool>(4)? {
                if !same {
                    return Err(StoreError::Conflict);
                }
                replay = Some(row.get::<_, String>(0)?);
                break;
            }
        }
        drop(rows);
        drop(stmt);
        if let Some((id, received, measured)) = latest {
            if let Some(previous) = replay {
                if previous == id && s.received_at_ms > received {
                    tx.execute(
                        "UPDATE quota_snapshots SET received_at_ms=? WHERE snapshot_id=?",
                        params![s.received_at_ms, id],
                    )?;
                }
                return Ok(());
            }
            if s.received_at_ms < received
                || [measured, last_measurement]
                    .into_iter()
                    .flatten()
                    .any(|old| s.provider_measured_at_ms.is_some_and(|new| new < old))
            {
                return Err(StoreError::Conflict);
            }
        }
        tx.execute("INSERT INTO quota_snapshots(snapshot_id,source_id,scope_id,metric_key,window_key,model_id,dimension_key,window_duration_ms,unit,scale,total_value,used_value,remaining_value,window_start_ms,reset_at_ms,observed_at_ms,fresh_until_ms,collection_mode,status,source_snapshot_digest,received_at_ms,last_distinct_at_ms,provider_measured_at_ms,account_attribution,unit_label)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?16,?23,?21,?22,?24)",
            params![Uuid::new_v4().to_string(),source,scope,q.metric.0,q.window.0,model,dimension,s.duration_ms,s.unit.key(),s.scale,s.total,s.used,s.remaining,s.window_start_ms,s.reset_at_ms,s.received_at_ms,expiry,mode,s.availability.key(),s.identity,s.provider_measured_at_ms,s.attribution.key(),distinct,s.unit.label()])?;
        Ok(())
    }
    pub fn latest_quota(
        &self,
        q: &QuotaQuery,
        now_ms: i64,
    ) -> Result<Option<QuotaView>, StoreError> {
        let model = q.model.map(|id| id.to_string());
        let mut stmt=self.conn.prepare("SELECT unit,scale,total_value,used_value,remaining_value,reset_at_ms,received_at_ms,last_distinct_at_ms,provider_measured_at_ms,collection_mode,account_attribution,status,
            status='unavailable' OR fresh_until_ms IS NULL OR ?1>fresh_until_ms OR (reset_at_ms IS NOT NULL AND ?1>=reset_at_ms) OR received_at_ms>?1 OR s.enabled=0 OR EXISTS(SELECT 1 FROM collector_state c WHERE c.source_id=q.source_id AND c.capability='quota' AND c.state<>'available'),unit_label,window_start_ms,window_duration_ms
            FROM quota_snapshots q JOIN collection_sources s USING(source_id) WHERE q.source_id=?2 AND q.scope_id=?3 AND metric_key=?4 AND window_key=?5 AND dimension_key=?6 ORDER BY received_at_ms DESC,q.rowid DESC")?;
        let mut rows = stmt.query(params![
            now_ms,
            q.source.to_string(),
            q.scope.to_string(),
            q.metric.0,
            q.window.0,
            model.as_deref().unwrap_or("total")
        ])?;
        let Some(r) = rows.next()? else {
            return Ok(None);
        };
        let mut latest = read_view(r)?;
        let mut boundaries = [r.get::<_, Option<i64>>(14)?, latest.reset_at_ms, r.get(15)?];
        if latest.availability == Availability::Unavailable
            && latest.attribution != Attribution::Unknown
        {
            while let Some(row) = rows.next()? {
                let older = read_view(row)?;
                if latest.attribution != older.attribution
                    || latest.unit != older.unit
                    || latest.scale != older.scale
                    || latest.manual != older.manual
                {
                    break;
                }
                // Do not bridge an explicit change of account binding, units or period.
                let previous = [
                    row.get::<_, Option<i64>>(14)?,
                    older.reset_at_ms,
                    row.get(15)?,
                ];
                if boundaries
                    .iter()
                    .zip(previous)
                    .any(|(new, old)| new.zip(old).is_some_and(|(a, b)| a != b))
                {
                    break;
                }
                for (known, old) in boundaries.iter_mut().zip(previous) {
                    *known = known.or(old);
                }
                if older.availability != Availability::Unavailable
                    && [older.used, older.remaining, older.total]
                        .iter()
                        .any(Option::is_some)
                {
                    latest.last_known = Some(LastKnownQuota {
                        total: older.total,
                        used: older.used,
                        remaining: older.remaining,
                        reset_at_ms: older.reset_at_ms,
                        received_at_ms: older.received_at_ms,
                        last_distinct_at_ms: older.last_distinct_at_ms,
                        provider_measured_at_ms: older.provider_measured_at_ms,
                        availability: older.availability,
                    });
                    break;
                }
            }
        }
        Ok(Some(latest))
    }
}

fn read_view(r: &rusqlite::Row<'_>) -> Result<QuotaView, StoreError> {
    Ok(QuotaView {
        unit: QuotaUnit::parse(&r.get::<_, String>(0)?, r.get(13)?)?,
        scale: r.get(1)?,
        total: r.get(2)?,
        used: r.get(3)?,
        remaining: r.get(4)?,
        reset_at_ms: r.get(5)?,
        received_at_ms: r.get(6)?,
        last_distinct_at_ms: r.get(7)?,
        provider_measured_at_ms: r.get(8)?,
        manual: r.get::<_, String>(9)? == "manual",
        attribution: match r.get::<_, String>(10)?.as_str() {
            "verified" => Attribution::Verified,
            "user_confirmed" => Attribution::UserConfirmed,
            _ => Attribution::Unknown,
        },
        availability: match r.get::<_, String>(11)?.as_str() {
            "available" => Availability::Available,
            "partial" => Availability::Partial,
            _ => Availability::Unavailable,
        },
        stale: r.get(12)?,
        last_known: None,
    })
}
