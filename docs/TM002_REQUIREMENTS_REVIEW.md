# TM-002 — Requirements and architecture review

**Status:** Owner decisions approved and incorporated into baseline. Historical review proposals below are superseded where inconsistent by the approved decision record.  
**Inputs:** PRD.md, ARCHITECTURE.md, ENERGY_METHODOLOGY.md, TEST_PLAN.md, BACKLOG.md, ROADMAP.md, OPENQUOTA_EVALUATION.md and accepted ADR-001-SELECTIVE-REUSE.md.  
**Scope:** Documentation only. No implementation, provider authentication, live device tests or dependency scans performed.

## 1. Baseline assessment

The product direction is sound: independent desktop application, local-first storage, four initial providers, separation of token counts, quota, hardware measurements and economic estimates. The current PRD specifies intentions but not enough observable behavior to guide implementation. The architecture identifies modules but lacks contracts, failure modes, privacy boundaries and a testable support matrix. Resolve the P0 decisions below before starting implementation. P1 decisions may be finalized within the corresponding feature issue before it is implemented.

## 2. Gap register and proposed requirements

| ID | Priority | Gap | Proposed decision / acceptance criterion | Follow-on |
|---|---|---|---|---|
| D01 | P0 | Subscription quota availability | Treat provider-reported quota as optional and separate from observed tokens. Support Claude Code logs without requiring automatic Claude quota until a documented authorized method is confirmed; manual quota snapshots permitted with source/time labels. Use documented Codex App Server read-only limits where supported. Never infer exact remaining tokens from percentages. | TM-006/007 |
| D02 | P0 | Scope of ordinary Claude/ChatGPT chat | Clearly distinguish coding-tool coverage from entire account activity. Ordinary browser/app chat is not assumed observed; no scraping or session credential collection. | TM-006/007 |
| D03 | P0 | Local LLM observability | Opt-in loopback gateway and supported log/API collectors. Only requests observed by a collector count. Preserve streaming and non-streaming behavior; cancellations or missing usage => unknown. No system-wide interception. | TM-008/009 |
| D04 | P0 | Event identity and token semantics | Use provider/source/account/host scope plus stable event ID; versioned normalized schema, raw provider-reported totals (metadata only), nullable categories, explicit cache/reasoning inclusion semantics, dedup across imported files and repeated reads. | TM-005 |
| D05 | P0 | Privacy and trust | No prompt/response/secret persistence or export. Explicit source opt-in, allowlisted metadata, redacted errors, no raw session logs in repo. No credential refresh or writeback by TokenMeter. Store needed app-owned credentials in OS keychain only. | TM-005/006/007/008/009 |
| D06 | P0 | Power vs energy | Separate W (sampled or estimated instantaneous/average power) from Wh/kWh (integrated energy); show measurement scope, missing intervals, source and quality. Do not treat GPU power as wall power, overlapping component scopes as additive, or concurrent work as exact per-request attribution. | TM-010 |
| D07 | P0 | Energy and price provenance | Cloud estimates use versioned model-specific research ranges; unsupported models remain unavailable unless labeled user assumptions. Local and cloud electricity rates separate, configurable currency, effective date and tax treatment; provider cost is not the user's bill. Subscription and API equivalent separate. | M4 |
| D08 | P0 | Platform acceptance | First validate native Windows x64, Linux x64 and macOS arm64; propose macOS Intel and other architectures after demand/CI feasibility review. Unsupported telemetry or Linux tray is not a full-app failure; declare capability matrix and provide visible fallback. | TM-004/010 |
| D09 | P0 | Third-party reuse | Accepted ADR-001 governs imports. Keep mandatory per-component validation. Do not adopt upstream authentication, branding, updater or entire codebase. | TM-003 |
| D10 | P1 | Background refresh | Proposed default cloud quota polling every 5 minutes, configurable and bounded by provider policies; local log watch/debounce or incremental poll, stale status on failure, rate-limit backoff, no refresh storm after sleep. User can pause all collectors. | M2/M5 |
| D11 | P1 | History and retention | Proposed indefinite retention of sanitized usage events on local disk until user deletes; configurable retention/clear history, UTC storage and user timezone display; CSV/JSON export only sanitized values. No cloud sync in MVP. | TM-005/M5 |
| D12 | P1 | Notifications | Threshold crossing rather than repeated alerts, reset-aware cooldown, user opt-in, unknown/stale quotas do not trigger low allowance alerts. | M5 |
| D13 | P1 | Project attribution | MVP optional local project alias/ID from known source metadata; unknown bucket; do not store full paths by default or assume all events attributable. GitHub remote/project integration and cross-host grouping deferred. | TM-005/M5 |
| D14 | P1 | Installation/distribution | Initial private test builds, no auto-updater until independent signing/update design; package prerequisites and smoke tests documented. Public release requires owner approval and signing/notarization review. | M6 |

## 3. Proposed functional scope

### Foundation release / feasibility
- Independent Rust core, Tauri 2 desktop shell, React/TypeScript interface and SQLite migrations.
- Minimal provider-neutral CLI/test harness optional to isolate ingestion; no live credentials in CI.
- Real sanitized Claude Code and Codex usage logs; real Ollama and LM Studio request usage; Codex quota where documented and authorized.
- Validate at least one local sensor measurement and energy integration using synthetic traces.
- Demonstrate restart persistence, idempotency, no sensitive contents and honest unknown/stale states.

### Desktop MVP v0.1.0
- Overview: observed tokens by provider/model/time; remaining allowances only when reported; reset times, data age and coverage labels.
- Provider settings: discover capabilities, select approved sources, configure manual snapshots and local endpoint opt-in, refresh/pause.
- History: time range and provider/model filter, daily aggregates from normalized events, CSV/JSON export and delete controls.
- Energy: local scoped telemetry, cloud estimates with ranges, methodology and rates; no misleading combined cost or exact cloud watts.
- Cost: separate subscription amount (manual), API-equivalent estimate, local electricity estimate, provider electricity estimate. No totals that imply equivalence.
- Tray/alerts with Linux fallback and opt-in thresholds.
- Out of scope: general browser chat interception, prompt content capture, automatic cloud synchronization, mobile, Apple Watch, dynamic island, benchmarking marketplace, emissions until documented factors, multi-host collection and remote gateway exposure.

## 4. Proposed architecture contracts

| Boundary | Inputs and outputs | Invariants / failure |
|---|---|---|
| UI -> Tauri commands | Typed validated requests and sanitized DTOs | No arbitrary filesystem/network command exposure; no credential retrieval via UI; strict IPC allowlist |
| Provider -> core | CapabilityDescriptor, UsageEvent batch, QuotaSnapshot, CollectorStatus | Separate quota and observed usage; provider version and source; unknown distinct from zero; read-only operations |
| Log ingestion -> storage | Scoped source ID, stable event ID, parser version, cursor/checkpoint | Bounded incremental reads; partial lines retried; file truncation/replacement; atomic cursor+events; unique constraint; no raw body persisted |
| Local gateway -> runtime | Authorized user-configured upstream, streaming or regular response | Bind loopback, require app-generated local auth or equivalent isolation, reject arbitrary upstream from request, no open proxy; preserve cancellation and streaming; capture usage metadata only |
| Telemetry -> energy | timestamp/interval, device/scope, watts or energy counter, quality | Counter rollover, gaps, suspend/resume, idle vs activity distinction, no unsupported hardware fabricated |
| Energy/pricing -> core | Normalized events, scoped samples, model methodology and versioned rates | Ranges for model estimates; no double-count cache/reasoning; rates timestamped; unsupported => unknown |
| Core -> SQLite | Versioned schema, transactional writes, query views | Foreign keys, migrations tested, idempotent import; single coordinated writer; atomic backups if implemented |
| Core -> UI | Coverage/status plus summaries | Show available, stale, partial, not configured, unsupported, permission denied, error; no zero substitution |
| Secrets -> OS store | App-owned secret references only when necessary | Not in SQLite/exports; fail closed if no secure store; do not harvest third-party OAuth tokens |

Core modules remain independent of Tauri: domain, providers, ingestion, storage, telemetry, energy, pricing and analytics. The desktop composition root owns scheduling, IPC, tray and notifications. Provider adapters do not call UI or manipulate another provider's credentials. Future sync/mobile consumes sanitized domain DTOs, not local paths or raw logs.

### Proposed data contract for TM-005

UsageEvent: schema_version, source_id, provider_id, runtime_version, account_scope_id (nullable pseudonymous ID), host_id, event_id, observed_at_utc, event_at_utc, model_id, optional project_id, input/output/cache_read/cache_write/reasoning token counts (nullable), provider_reported_total (nullable), counting_semantics_version, duration_ms, status and provenance. Raw payloads are forbidden. Do not compute a combined total until inclusion/exclusion rules are defined for each adapter.

QuotaSnapshot: provider/account scope, metric/window ID, unit (percent, tokens, credits, etc.), total/used/remaining (nullable), reset_at, collected_at, source, expiry/stale status. No assumption that percentages are token-denominated.

PowerSample: scope/device, sampled_at_utc, interval, watts or counter, unit, method, quality. EnergyEstimate: source linkage, scope, method/version, min/max or measured value, interval, confidence/coverage, assumption IDs. Rate: scope, currency, rate_per_kwh, effective_from, optional effective_to, source. Preserve historical assumptions when rates change.

## 5. Security and test additions

- Model threat boundaries: local logs may contain hostile content; parse as inert data, bounded size/depth; constrain paths, avoid unintended symlink traversal; never execute contents.
- Validate gateway origin/auth and upstream allowlist; avoid DNS rebinding/SSRF and credential forwarding to unintended hosts; no prompt logging even on error. No remote binding or automatic traffic interception.
- Test duplicate file imports, restart, partial writes, truncation, counter reset, child replay, cache/reasoning inclusion, UTC/DST grouping, malformed records and missing model.
- Verify cloud quota stale/backoff/offline behaviors and source policy authorization. No unsupported credential fallback.
- Test each platform's filesystem paths, permissions, keychain availability, packaging and no-tray fallback. Build tests on all supported OSes, explicit live-test coverage by platform/runtime version; mark unavailable data honestly.
- Verify local telemetry integration: 100 W x 1 h = 0.1 kWh; missing intervals, rollover and overlapping scopes; no exact per-task attribution if shared workload. Test effective-dated local/cloud rates and range arithmetic.
- Pre-reuse gate: ADR-001 evidence required per component before integrating source; compare with independently authored implementation. No real credentials during extraction. No code imported here.

## 6. Historical owner review requested (P0)

1. Approve a conditional Claude quota requirement (local log history and clearly labeled manual snapshot acceptable until authorized automatic access exists).
2. Confirm initial OS targets: Windows x64, Linux x64, macOS arm64; treat other architectures as later validation, not falsely supported.
3. Approve local gateway opt-in and no default interception, no remote access, no raw prompt/response persistence.
4. Confirm separate local electricity bill rate and cloud data-center assumed rate, with unavailable/uncertainty labels; no default invented cloud coefficients.
5. Confirm phased MVP scope (foundation feasibility before dashboard/tray/installer polish); keep mobile, cloud sync and general chat collection outside MVP.
6. Decide whether to separate the pre-reuse gate into its own blocking issue to allow independently authored scaffolding to proceed once TM-002 closes. Current dependency graph remains unchanged; TM-003 stays open with gate outstanding. Independent code does not require an upstream reuse gate, but current issue dependency must be explicitly adjusted before downstream work.

P1 proposals (refresh cadence, retention, project aliases, notifications, signing) can be refined as the affected work begins. TokenMeter's own license decision remains deferred.

## 7. Acceptance and next steps

- PRD and MVP scope: initial engineering review complete, P0 owner decisions pending.
- Provider, storage, telemetry and UI interfaces: initial engineering review complete; proposed contracts above are not final implementation specifications.
- Architecture decisions and unresolved questions: documented, awaiting owner review.
- After owner review, update PRD/ARCHITECTURE/TEST_PLAN and issue acceptance criteria as appropriate, then close TM-002. No implementation should begin under this review alone.

No code, provider credentials, repository visibility, or license modified.

## 8. Final owner decisions — accepted 2026-11-28 (US Central)

1. Automatic Claude subscription quota tracking is mandatory before MVP release, through an authorized read-only method; manual entry does not satisfy the gate. If no authorized path is available, release remains blocked.
2. Initial targets: Windows x64, Linux x64, macOS Apple Silicon.
3. Opt-in localhost gateway and supported logs/APIs for local LLMs.
4. Separate independently configurable local and cloud electricity rates.
5. Develop the complete desktop MVP together; internal technical spikes are permitted but no separate prototype release.
6. Create dedicated mandatory blocking validation issue [TM-011](https://github.com/b2mustang/TokenMeter/issues/11) and close TM-003 evaluation. Independently authored work is not blocked by source reuse validation; any reuse is blocked until its gate passes.

The updated [PRD](PRD.md), [architecture](ARCHITECTURE.md), [test plan](TEST_PLAN.md), [energy methodology](ENERGY_METHODOLOGY.md), [backlog](BACKLOG.md) and [roadmap](../ROADMAP.md) supersede inconsistent earlier proposals. P1 implementation defaults remain unresolved. No implementation or live tests have occurred.