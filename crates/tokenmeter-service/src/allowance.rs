//! One form for the allowance windows of every tool, and when to alert the user.
use std::collections::BTreeMap;

use crate::profile::SourceName;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AllowanceWindow {
    pub source: SourceName,
    /// The tool's identifier of the limit.
    pub limit: String,
    pub name: Option<String>,
    pub window_minutes: Option<i64>,
    /// Percentage points times 10,000.
    pub used_scale4: i64,
    pub reset_at_ms: Option<i64>,
    /// No longer the current value.
    pub stale: bool,
}

impl AllowanceWindow {
    /// Such as `Codex, 5-hour window`.
    pub fn title(&self) -> String {
        let tool = match self.source {
            SourceName::CodexQuota => "Codex",
            _ => "Claude Code",
        };
        let length = match self.window_minutes {
            None => "current window".to_owned(),
            Some(m) if m % 1440 == 0 => format!("{}-day window", m / 1440),
            Some(m) if m % 60 == 0 => format!("{}-hour window", m / 60),
            Some(m) => format!("{m}-minute window"),
        };
        match &self.name {
            Some(name) => format!("{tool}, {name}, {length}"),
            None => format!("{tool}, {length}"),
        }
    }

    /// Rounded down, so that 100% always means that nothing is left.
    pub fn percent(&self) -> i64 {
        self.used_scale4 / 10_000
    }

    fn key(&self) -> String {
        let minutes = self.window_minutes.unwrap_or(0);
        format!("{:?}/{}/{minutes}", self.source, self.limit)
    }
}

/// The windows that have just reached the user's threshold. Each alerts once and
/// then stays silent until it resets. `sent` holds the end of each silence.
pub(crate) fn due(
    windows: &[AllowanceWindow],
    percent: u8,
    sent: &mut BTreeMap<String, i64>,
    now: i64,
) -> Vec<AllowanceWindow> {
    sent.retain(|_, until| *until > now);
    windows
        .iter()
        .filter(|w| !w.stale && w.percent() >= i64::from(percent))
        .filter(|w| {
            let length = w
                .window_minutes
                .map_or(DAY_MS, |m| m.saturating_mul(60_000));
            let until = w.reset_at_ms.unwrap_or(now.saturating_add(length));
            let key = w.key();
            let first = !sent.contains_key(&key);
            if first {
                sent.insert(key, until);
            }
            first
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(used_percent: i64, reset_at_ms: Option<i64>) -> AllowanceWindow {
        AllowanceWindow {
            source: SourceName::CodexQuota,
            limit: "codex".into(),
            name: None,
            window_minutes: Some(300),
            used_scale4: used_percent * 10_000,
            reset_at_ms,
            stale: false,
        }
    }

    #[test]
    fn a_window_alerts_once_until_it_resets() {
        let mut sent = BTreeMap::new();
        let mut alerts = |window: AllowanceWindow, now| due(&[window], 80, &mut sent, now).len();
        assert_eq!(alerts(window(79, Some(1_000)), 1), 0);
        assert_eq!(alerts(window(80, Some(1_000)), 2), 1);
        // Neither more use, nor a dip, nor a moved reset time repeats it.
        assert_eq!(alerts(window(95, Some(1_000)), 3), 0);
        assert_eq!(alerts(window(10, Some(1_000)), 4), 0);
        assert_eq!(alerts(window(85, Some(1_007)), 5), 0);
        // The next period starts afresh.
        assert_eq!(alerts(window(85, Some(2_000)), 1_000), 1);
        // Without a reset time, the length of the window is used.
        assert_eq!(alerts(window(85, None), 2_000), 1);
        assert_eq!(alerts(window(85, None), 2_000 + 299 * 60_000), 0);
        assert_eq!(alerts(window(85, None), 2_000 + 300 * 60_000), 1);
    }

    #[test]
    fn old_readings_never_alert_and_windows_are_independent() {
        let mut sent = BTreeMap::new();
        let stale = AllowanceWindow {
            stale: true,
            ..window(100, None)
        };
        assert!(due(&[stale], 80, &mut sent, 1).is_empty());
        let week = AllowanceWindow {
            window_minutes: Some(10_080),
            ..window(90, None)
        };
        let claude = AllowanceWindow {
            source: SourceName::ClaudeQuota,
            ..window(90, None)
        };
        let all = [window(90, None), week, claude];
        assert_eq!(due(&all, 80, &mut sent, 1).len(), 3);
        let titles = all.map(|w| w.title());
        assert_eq!(
            titles,
            [
                "Codex, 5-hour window",
                "Codex, 7-day window",
                "Claude Code, 5-hour window"
            ]
        );
        // 99.9% must not read as used up.
        let almost = AllowanceWindow {
            used_scale4: 999_000,
            ..window(0, None)
        };
        assert_eq!(almost.percent(), 99);
    }
}
