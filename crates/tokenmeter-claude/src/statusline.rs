//! Projection of Claude Code's documented status-line callback onto subscription quota.
//! The payload carries neither an account identity nor a provider measurement time.

use std::{fmt, io::Read, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use tokenmeter_core::quota::{
    Attribution, Availability, QuotaKey, QuotaQuery, QuotaSnapshot, QuotaUnit,
};
use uuid::Uuid;

pub const MAX_STATUSLINE_BYTES: usize = 64 * 1024;
const PERCENT_100: u32 = 1_000_000;
/// The first 2.1.x patch that documents subscription windows in the callback.
const OLDEST_PATCH: u16 = 80;
/// The newest 2.1.x patch whose callback schema has been reviewed. Later patches
/// are accepted and reported as unreviewed. Raise this only after a review.
const NEWEST_REVIEWED_PATCH: u16 = 333;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusError {
    ReadFailed,
    InputTooLarge,
    InvalidPayload,
    UnsupportedVersion,
    InvalidPercentage,
    InvalidTimestamp,
    InvalidBinding,
}

impl fmt::Display for StatusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for StatusError {}

/// A 2.1.x version at or above the first documented status-line schema. Live
/// verification of a particular build, account and platform is recorded separately.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClaudeVersion {
    patch: u16,
}

impl ClaudeVersion {
    /// Whether this patch falls within the reviewed schema range.
    pub fn is_reviewed(self) -> bool {
        self.patch <= NEWEST_REVIEWED_PATCH
    }
}

impl FromStr for ClaudeVersion {
    type Err = StatusError;
    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let patch = input
            .strip_prefix("2.1.")
            .ok_or(StatusError::UnsupportedVersion)?;
        if patch.starts_with('0') || !patch.bytes().all(|b| b.is_ascii_digit()) {
            return Err(StatusError::UnsupportedVersion);
        }
        let patch = patch
            .parse::<u16>()
            .map_err(|_| StatusError::UnsupportedVersion)?;
        if patch < OLDEST_PATCH {
            return Err(StatusError::UnsupportedVersion);
        }
        Ok(Self { patch })
    }
}
impl fmt::Display for ClaudeVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "2.1.{}", self.patch)
    }
}
impl Serialize for ClaudeVersion {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}
impl<'de> Deserialize<'de> for ClaudeVersion {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?.parse().map_err(de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct QuotaWindow {
    pub used_scale4: Option<u32>,
    pub resets_at_ms: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Eq, PartialEq)]
pub struct StatusReport {
    pub version: ClaudeVersion,
    pub five_hour: Option<QuotaWindow>,
    pub seven_day: Option<QuotaWindow>,
}

impl StatusReport {
    /// Revalidate a typed spool entry or a report constructed by the caller.
    pub fn validate(&self) -> Result<(), StatusError> {
        for window in [self.five_hour, self.seven_day].into_iter().flatten() {
            if window.used_scale4.is_some_and(|n| n > PERCENT_100) {
                return Err(StatusError::InvalidPercentage);
            }
            if window.resets_at_ms.is_some_and(|n| n < 0 || n % 1000 != 0) {
                return Err(StatusError::InvalidTimestamp);
            }
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for StatusReport {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Stored {
            version: ClaudeVersion,
            five_hour: Option<QuotaWindow>,
            seven_day: Option<QuotaWindow>,
        }
        let Stored {
            version,
            five_hour,
            seven_day,
        } = Stored::deserialize(d)?;
        let report = Self {
            version,
            five_hour,
            seven_day,
        };
        report.validate().map_err(de::Error::custom)?;
        Ok(report)
    }
}

// RawValue retains the exact lexical form of allowed numbers. Other JSON fields
// are skipped by serde; they are never serialized into the local spool or errors.
#[derive(Deserialize)]
struct Callback<'a> {
    #[serde(borrow)]
    version: Option<&'a RawValue>,
    #[serde(borrow)]
    rate_limits: Option<&'a RawValue>,
}

#[derive(Default, Deserialize)]
struct Limits<'a> {
    #[serde(borrow)]
    five_hour: Option<&'a RawValue>,
    #[serde(borrow)]
    seven_day: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct ProviderWindow<'a> {
    #[serde(borrow)]
    used_percentage: Option<&'a RawValue>,
    resets_at: Option<i64>,
}

/// Parse only JSON objects. Serde's derived struct visitor also accepts positional
/// arrays, which are outside the documented callback contract.
fn object<'a, T: Deserialize<'a>>(input: &'a [u8]) -> Result<T, StatusError> {
    if input.iter().copied().find(|b| !b.is_ascii_whitespace()) != Some(b'{') {
        return Err(StatusError::InvalidPayload);
    }
    serde_json::from_slice(input).map_err(|_| StatusError::InvalidPayload)
}

/// Convert a JSON number into integer millionths of the full allowance. Extra
/// trailing zeros and scientific notation are exact; values between representable
/// scale-4 percentages cannot be silently rounded into a reported value.
fn percent(raw: &RawValue) -> Result<u32, StatusError> {
    let token = raw.get();
    let (mantissa, exponent) = token.split_once(['e', 'E']).unwrap_or((token, "0"));
    let negative = mantissa.starts_with('-');
    let unsigned = mantissa.strip_prefix('-').unwrap_or(mantissa);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    if whole.is_empty()
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(StatusError::InvalidPercentage);
    }
    let digits = format!("{whole}{fraction}");
    let nonzero = digits.trim_start_matches('0');
    if nonzero.is_empty() {
        return Ok(0);
    }
    if negative {
        return Err(StatusError::InvalidPercentage);
    }
    let coefficient = nonzero.trim_end_matches('0');
    let trailing = nonzero.len() - coefficient.len();
    let exponent = exponent
        .parse::<i32>()
        .map_err(|_| StatusError::InvalidPercentage)?;
    // Input size bounds both lengths. Use i64 so even extreme i32 exponents
    // cannot overflow while accounting for the decimal point.
    let shift = i64::from(exponent) - fraction.len() as i64 + trailing as i64 + 4;
    if shift < 0 || coefficient.len() as i64 + shift > 7 {
        return Err(StatusError::InvalidPercentage);
    }
    let value = coefficient
        .parse::<u32>()
        .map_err(|_| StatusError::InvalidPercentage)?
        * 10u32.pow(shift as u32);
    if value > PERCENT_100 {
        return Err(StatusError::InvalidPercentage);
    }
    Ok(value)
}

fn window(raw: &RawValue) -> Result<QuotaWindow, StatusError> {
    let window: ProviderWindow<'_> = object(raw.get().as_bytes())?;
    let used_scale4 = window.used_percentage.map(percent).transpose()?;
    let resets_at_ms = window
        .resets_at
        .map(|n| {
            if n < 0 {
                return Err(StatusError::InvalidTimestamp);
            }
            n.checked_mul(1000).ok_or(StatusError::InvalidTimestamp)
        })
        .transpose()?;
    Ok(QuotaWindow {
        used_scale4,
        resets_at_ms,
    })
}

pub fn parse_statusline(input: impl Read) -> Result<StatusReport, StatusError> {
    let mut bytes = Vec::new();
    input
        .take(MAX_STATUSLINE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| StatusError::ReadFailed)?;
    if bytes.len() > MAX_STATUSLINE_BYTES {
        return Err(StatusError::InputTooLarge);
    }
    let callback: Callback<'_> = object(&bytes)?;
    let raw = callback.version.ok_or(StatusError::UnsupportedVersion)?;
    let text =
        serde_json::from_str::<String>(raw.get()).map_err(|_| StatusError::UnsupportedVersion)?;
    let version = text.parse()?;
    let limits: Limits<'_> = callback
        .rate_limits
        .map(|value| object(value.get().as_bytes()))
        .transpose()?
        .unwrap_or_default();
    Ok(StatusReport {
        version,
        five_hour: limits.five_hour.map(window).transpose()?,
        seven_day: limits.seven_day.map(window).transpose()?,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowKind {
    FiveHour,
    SevenDay,
}
impl WindowKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::FiveHour => "five_hour",
            Self::SevenDay => "seven_day",
        }
    }
    fn duration_ms(self) -> i64 {
        match self {
            Self::FiveHour => 5 * 3_600_000,
            Self::SevenDay => 7 * 24 * 3_600_000,
        }
    }
}

pub fn quota_query(source: Uuid, scope: Uuid, window: WindowKind) -> QuotaQuery {
    QuotaQuery {
        source,
        scope,
        metric: QuotaKey::new("subscription").expect("constant metric key"),
        window: QuotaKey::new(window.key()).expect("constant window key"),
        model: None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountBinding {
    Unknown,
    UserConfirmed,
}

/// Project a single *local* spool receipt into both windows. A retry uses the
/// original UUID and receipt time. A later transition to an earlier value has a
/// new UUID. Store::store_quotas commits the pair atomically and tracks identical
/// consecutive observations without extending their last-distinct timestamp.
pub fn snapshots(
    report: &StatusReport,
    source: Uuid,
    scope: Uuid,
    receipt_id: Uuid,
    received_at_ms: i64,
    binding: AccountBinding,
) -> Result<[QuotaSnapshot; 2], StatusError> {
    report.validate()?;
    if received_at_ms < 0 {
        return Err(StatusError::InvalidTimestamp);
    }
    if source.is_nil() || scope.is_nil() || receipt_id.is_nil() {
        return Err(StatusError::InvalidBinding);
    }
    Ok([
        (WindowKind::FiveHour, report.five_hour),
        (WindowKind::SevenDay, report.seven_day),
    ]
    .map(|(kind, window)| {
        let mut hash = Sha256::new();
        hash.update(b"TokenMeter/ClaudeQuotaReceipt/v1");
        for id in [source, scope, receipt_id] {
            hash.update(id.as_bytes());
        }
        hash.update(kind.key().as_bytes());
        let used = window.and_then(|w| w.used_scale4);
        let reset_at_ms = window.and_then(|w| w.resets_at_ms);
        let availability = match (used, reset_at_ms) {
            (None, _) => Availability::Unavailable,
            (Some(_), None) => Availability::Partial,
            (Some(_), Some(_)) => Availability::Available,
        };
        QuotaSnapshot {
            query: quota_query(source, scope, kind),
            identity: hash.finalize().into(),
            unit: QuotaUnit::Percent,
            scale: 4,
            total: used.map(|_| i64::from(PERCENT_100)),
            used: used.map(i64::from),
            remaining: used.map(|v| i64::from(PERCENT_100 - v)),
            duration_ms: Some(kind.duration_ms()),
            window_start_ms: None,
            reset_at_ms,
            received_at_ms,
            provider_measured_at_ms: None,
            fresh_until_ms: None,
            availability,
            attribution: match binding {
                AccountBinding::Unknown => Attribution::Unknown,
                AccountBinding::UserConfirmed => Attribution::UserConfirmed,
            },
        }
    }))
}
