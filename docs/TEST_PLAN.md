# Test plan — v0.1.0 approved requirements

**Status:** Baseline updated 2026-11-28. Tests below are planned, not executed. Release acceptance is for the complete desktop MVP, not a standalone technical prototype.

## Required release verification

| Test ID | Area | Acceptance / evidence |
|---|---|---|
| T01 | Claude automatic quota (RG-01, TM-006) | Document permitted method and provider authorization; with consented real subscription, verify automatic retrieval and periodic refresh of quota against official display, correct account, timestamp, units and resets where exposed. Validate on Windows x64, Linux x64, macOS arm64. Manual entry, mock data, log-derived guesses or unsupported OAuth cannot pass. |
| T02 | Claude quota failure handling | Offline, expired auth, provider error, rate limit and sleep/resume => appropriate stale/error state, bounded backoff, no credential harvesting/writeback or quota change. No authorized integration => release blocked; escalate. |
| T03 | Claude Code and Codex logs | Real sanitized samples reconcile token counts; synthetic duplicate, child replay, partial writes, rotation, resets, missing models, cache/reasoning semantics, account isolation. Ordinary chat coverage labeled. |
| T04 | Codex quota | Documented permitted interface, validate supported account/version, quota units/reset and stale/backoff; no internal unsupported credential fallback. |
| T05 | Ollama and LM Studio | Opt-in gateway and supported logs/APIs; compare streaming/non-streaming final usage, canceled calls, missing counters, bypass and restart. No false coverage or double count. |
| T06 | Gateway security | Loopback binding; explicit opt-in, auth/isolation, approved upstream, SSRF/DNS rebinding and arbitrary proxy negative cases; bounded parsing, cancellation and no prompt/response persistence. |
| T07 | Persistence | Reimport fixtures twice, restart, migration, partial/rotated files, overlapping sources, atomic cursor+event, UTC/DST grouping and nullable values. |
| T08 | Hardware telemetry | Sample available sensor(s), scope and permissions per target; unsupported state; suspend/gaps, shared workload and rollover. |
| T09 | Energy | 100 W for one hour = 0.1 kWh. Verify gaps, overlapping scopes, unknown model ranges and versioned assumptions. GPU energy not wall energy. |
| T10 | Independent electricity rates | Same 1 kWh at local $0.15 and cloud $0.08 => $0.15 and $0.08 respectively. Changing local rate leaves cloud result unchanged, and vice versa. Historical effective dates and estimate range arithmetic correct; currency clearly labeled. |
| T11 | UI, tray, history and notifications | Full dashboard, provider status, pause/refresh, history/filter, tray or Linux fallback, configurable alerts, export/delete; stale quota never shown as live or triggers misleading low-quota alert. |
| T12 | Privacy and security | Synthetic secret/prompt/response markers absent from DB, diagnostics and exports; metadata allowlist, bounded input, safe paths, least privilege IPC and OS secrets unavailable behavior. |
| T13 | Cross-platform builds and installs | CI compile/test and actual installer/UI smoke on Windows x64, Linux x64, macOS arm64. Record OS/runtime versions, architecture, provider capabilities, missing sensors and permissions. |
| T14 | Third-party reuse | ADR-001 / TM-011 provenance, licenses/notices, dependency/security audit, isolated extraction and privacy/portability test evidence per reused component before merge. Rejected components independently implemented or deferred. |
| T15 | Release integration | All required MVP functions tested together, documented limitations, separate pricing/costs, security/licensing and signing readiness; owner release approval. No partial prototype declared MVP. |

Synthetic fixtures only in CI/repository. Consented live-account/device tests must use sanitized outputs; never commit credentials or raw conversation logs. Record test ID, date, environment, source/version, expected/actual, pass/fail, evidence and issue link. Any failing mandatory release gate blocks publication.
