# Test plan — v0.1.0 approved requirements

**Status:** Baseline updated 2026-11-28. [Progress](#progress) says what has been done since. No test below has fully passed yet unless it says so there. Release acceptance is for the complete desktop MVP, not a standalone technical prototype.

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

## Progress

As of 2026-12-31. "Synthetic" means automated tests with made-up data, which CI runs on Windows x64, Linux x64 and macOS arm64. Details and evidence are in [Coverage, security and license review](COVERAGE_AND_SECURITY.md).

| Test ID | Done | Missing |
|---|---|---|
| T01 | Two live comparisons on Windows, [equal to `/usage` or 1 point lower](TM006_VALIDATION.md#comparison-with-the-usage-display), which the owner accepted as accurate enough | Linux and macOS, longer observation, account switch, the owner's decision on RG-01 |
| T02 | Synthetic: old, missing, repeated and conflicting readings, a full queue, withdrawn consent | Live: offline, signed out, reset, sleep |
| T03 | Synthetic: duplicates, replays, partial lines, rotation, archives, missing values. Real logs of both tools on one Windows computer: equal to a second count, and for Codex explained against its own running totals | Claude Code against usage that Anthropic reports. Real logs on Linux and macOS |
| T04 | Synthetic Codex server: limits, resets, failures, waiting times, sleep. On Windows, the real Codex while signed out, and one signed-in reading that matched the display of Codex | A live reset and a change of account. Linux and macOS |
| T05 | Synthetic: with and without streaming, cancellation, missing counters, restart. One streamed request to a real Ollama on Windows | Other endpoints of Ollama, a real LM Studio, Linux and macOS |
| T06 | Synthetic over real loopback connections: all listed cases | Nothing known |
| T07 | Synthetic: all listed cases | Nothing known |
| T08 | Synthetic: gaps, sleep, overlapping sensors, unsupported systems. A real NVIDIA card on Windows, idle | Load, a wall meter, real AMD and processor sensors on Linux |
| T09 | Synthetic: all listed cases, including 100 W for one hour | Nothing known |
| T10 | Synthetic: all listed cases | Nothing known |
| T11 | Synthetic: all functions of the window and the alerts. Keyboard use and contrast in Chromium | A person who uses the installed application, its tray menu and a real notification |
| T12 | Synthetic: markers in database, settings, exports and messages, limits, permissions, missing credential store | An independent review, if the owner wants one |
| T13 | In CI, the package of each system is installed, opened, closed, updated and removed. Stored data survives. The Linux package also installs on clean Ubuntu 22.04 and 24.04 images | A person who installs and uses it on each system, and other versions of the systems |
| T14 | Not needed so far, because no component was reused. Licenses and advisories of all dependencies were checked | Repeat before any reuse |
| FR-13 | Synthetic: start, stop, continue, restart, deletion, exports, a clock that is set back. No test ID yet, because it is not a release gate | A person who uses a task with real work |
| FR-14 | Synthetic: shared folder with two installations, damaged and forged files, a lost folder, time limits, privacy; report server over TLS with other certificates, keys, names and rights | A real network share or server with several people |
| FR-15 | Synthetic: gateway over TLS in front of a made-up model server, keys, refused commands, restart, stop, a damaged file. One request to a real Ollama on Windows | LM Studio, and several people with their tools |
| TM-016 | In CI on Windows and Ubuntu: install, set up, use as a service, update and remove the server | An administrator who runs it in a real company network |
| T15 | Not started | Everything above, signing, and the owner's approval |
