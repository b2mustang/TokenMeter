# TM-003 — OpenQuota technical and licensing evaluation

**Date:** 2026-11-28 | **Decision status:** Architecture strategy approved; mandatory component validation pending | **Scope:** Static source and documentation review; no application code changed.

## Executive decision

Maintain TokenMeter as an independent Tauri 2 / Rust / React / SQLite project. Selectively adapt audited, permissively licensed OpenQuota parsing and test components where they outperform a fresh implementation. Do not fork the full application or import its authentication clients, updater configuration, brand assets, or all-provider registry. This decision is consistent with TokenMeter's PRD and architecture: cloud and local inference are first-class inputs, while hardware energy, data provenance, durable usage events and future mobile clients require an independent core.

## Evidence and review boundaries

Upstream: https://github.com/deviffyy/OpenQuota. Reviewed source snapshot: [0b21b354e1a0a3f65d78900ec244c43f581542e2](https://github.com/deviffyy/OpenQuota/commit/0b21b354e1a0a3f65d78900ec244c43f581542e2), identified by repository commit search (package version 0.5.0 in observed manifest). Source paths below refer to that snapshot unless noted. Public README/provider documentation and provider policy pages were also reviewed on the evaluation date. This is not a full security audit: no builds, dependency vulnerability scans, full transitive license audit, authenticated network calls or runtime tests were executed. A pinned revision must be rechecked immediately before copying any code.

## Product and architecture fit

| Area | Observed evidence | Implication |
|---|---|---|
| Desktop shell | Tauri 2 and Rust; Svelte/TypeScript frontend | Backend stack aligns; UI rewrite or framework switch would be necessary for a fork |
| Platform | Windows, Linux and macOS packages documented; native credential and tray dependencies | Good reference; platform behavior not independently validated |
| Provider abstraction | providers/mod.rs: UsageProvider refresh returns ProviderSnapshot; optional cache/account identity, API-key functions | Useful design reference; not an event-first interface. Keep TokenMeter's own adapter boundary |
| Persistence | Cargo manifest includes bundled rusqlite; log_usage.rs stores parsed log cache with schema version, size and modification time | SQLite aligns; build durable event schema, transactional cursors and dedup independently |
| Claude/Codex | Separate auth, client, mapping and local usage modules | Parsing can be isolated from risky network authentication |
| Local inference | No Ollama/LM Studio adapters in reviewed provider registry | New implementation required |
| Hardware and energy | Not evidenced by inspected module tree and documented features | New implementation required; do not equate API dollars with electricity |
| Desktop experience | Tray, notifications, refresh, updater, Linux fallback in lib.rs | Reference design; do not import upstream identity, updater or signing configuration |
| Quality | package.json describes Vitest, lint, contract checks, Rust format/Clippy/tests; parser modules include tests | Useful fixture patterns; actual passing status unverified |

The Rust manifest includes reqwest (blocking, rustls), chrono, serde, walkdir, rusqlite, Tauri plugins and platform-specific security-framework (macOS), Windows credential APIs and secret-service/zbus (Linux). Extracting parsers requires removing dependencies on upstream pricing, storage, logging, model and provider-error types. Do not import a desktop-specific dependency graph into tokenmeter-core.

## Provider source review

### Claude Code — conditional parser reuse; quota access gated

[local_usage.rs](https://github.com/deviffyy/OpenQuota/blob/0b21b354e1a0a3f65d78900ec244c43f581542e2/src-tauri/src/providers/claude/local_usage.rs) (notably lines 26–48, 245–432): extracts timestamps/model, input/output, cache reads and cache creation split by duration, message/request identity and sidechain metadata. Deduplication favors primary over sidechain records and more complete events. Missing message IDs bypass dedup; optional counts default to zero in some paths. Adapt rather than wholesale copy. Preserve source/account/session identity, nullable unknowns and per-event cache semantics; test overlapping directories, repeated IDs, nested advisor events, partial writes and schema evolution. Keep raw content in memory only, bounded and never persisted.

[auth.rs](https://github.com/deviffyy/OpenQuota/blob/0b21b354e1a0a3f65d78900ec244c43f581542e2/src-tauri/src/providers/claude/auth.rs) and [client.rs](https://github.com/deviffyy/OpenQuota/blob/0b21b354e1a0a3f65d78900ec244c43f581542e2/src-tauri/src/providers/claude/client.rs): the client uses existing CLI subscription OAuth material and a Claude Code user-agent, with refresh handling; upstream documentation describes write-back to the original credential source. This raises policy, credential rotation, concurrency and privilege risks. The official Anthropic legal/compliance documentation restricts third-party Claude login and use of subscription OAuth credentials. It does not establish a supported third-party read-only quota endpoint. Do not copy the auth/client implementation or offer Claude login. Start with consented local log import, manually entered quota snapshots if desired, and supported organization/API usage reporting only where appropriate. Do not infer remaining quota from token logs. Enable automatic quota only with documented authorization for the intended use. This is an explicit conditional scope limitation for TM-006, not a claim that the upstream author violated a policy.

### Codex — conditional parser reuse; supported app-server integration

[local_usage.rs](https://github.com/deviffyy/OpenQuota/blob/0b21b354e1a0a3f65d78900ec244c43f581542e2/src-tauri/src/providers/codex/local_usage.rs) (lines 255–312, 372–425): tracks model and token-count events; prefers last usage, otherwise derives differences from cumulative counters; ignores repeated totals and replayed child history. Cached input is treated as part of input; reasoning and reported totals need explicit normalization. Current fallback can sum input, output and reasoning, which must be validated against actual provider semantics to prevent double counting. Preserve provider-reported totals separately. Test resets, rollovers, archived sessions, child replay, imported duplicates, missing counters, unknown model and malformed records. Upstream documentation describes local CLI logs and CODEX_HOME discovery; ordinary ChatGPT chat history is not guaranteed.

[client.rs](https://github.com/deviffyy/OpenQuota/blob/0b21b354e1a0a3f65d78900ec244c43f581542e2/src-tauri/src/providers/codex/client.rs) uses a direct ChatGPT backend usage route and OAuth refresh; also contains a rate-limit reset credit consumption operation. Do not import these clients or any quota-changing actions. Prefer the documented Codex App Server account/rateLimits/read (and account/usage/read where supported by installed version), authenticated through supported Codex mechanisms. Confirm method/version, account type, policy, reset/window definitions and handling for API-only accounts. No scraping or bypass. TokenMeter stays read-only.

## Component disposition

| Component | Action | Gate |
|---|---|---|
| Claude/Codex local parsers and synthetic tests | Conditional adaptation | Pin, review dependency closure, preserve MIT notices, prove parity and privacy |
| log_usage.rs file fingerprint and cache design | Reference / selective adaptation | Test truncation, replacement, partial writes; prefer incremental bounded ingestion |
| providers/mod.rs / registry | Reference only | Implement own capability-based trait; quota separate from event collection |
| pricing/rates.rs | Reference or audited adaptation | Model/rate version provenance, missing rates unknown, no unsupported default discounts; separate API equivalent from electricity |
| auth.rs / client.rs for both providers | Reject direct reuse | Supported interfaces and policy approval only |
| OS credential handling, tray fallback, CI patterns | Reference | Review narrow dependencies, permissions and platform test results |
| Svelte frontend, icons, all-provider registry, settings | Do not import | Own React interface and product identity |
| Updater / release keys and endpoints | Do not import | TokenMeter-specific signing, identifiers, endpoints, secure key custody |
| Ollama/LM Studio, telemetry, energy | Independent implementation | Documented APIs, explicit coverage, scope and uncertainty |

## Alternatives and decision matrix

Scores are engineering judgment (1 weak, 5 strong), not benchmark results. Weight: product fit 30%, speed to cloud proof 20%, maintainability 20%, security/policy control 20%, future platform reuse 10%.

| Alternative | Fit | Speed | Maintainability | Control | Reuse | Weighted /5 |
|---|---:|---:|---:|---:|---:|---:|
| Full fork/adoption | 2 | 5 | 2 | 2 | 2 | 2.6 |
| Independent app + selective adaptation | 5 | 4 | 4 | 5 | 5 | 4.6 |
| Entirely fresh implementation | 5 | 2 | 5 | 5 | 5 | 4.4 |

A full fork is quickest for an existing quota UI but inherits extra providers, a Svelte stack, credential behaviors, and upstream release coupling. A clean implementation maximizes ownership but repeats tricky log-format work. Selective adaptation wins narrowly and is conditional: if legal provenance or extraction complexity is unfavorable, implement the parser independently from documented formats and synthetic fixtures. Do not make a GitHub fork or import source yet.

## Licensing and distribution

Pinned [LICENSE](https://github.com/deviffyy/OpenQuota/blob/0b21b354e1a0a3f65d78900ec244c43f581542e2/LICENSE) is MIT, copyright 2026 deviffyy. MIT permits modification, private and public distribution, and commercial use, with retention of the copyright and permission notice in copies/substantial portions; it disclaims warranty. It does not require TokenMeter's independent code to be open source. It does not grant provider API authorization, trademark rights or a blanket license to unrelated assets/dependencies.

Before incorporation:
1. Pin exact upstream SHA and record each imported file, original path, license and modifications in THIRD_PARTY_NOTICES.md or a provenance manifest.
2. Preserve the complete upstream MIT text and copyright in the repo and distributed packages; retain existing file-level notices. Do not relicense away upstream rights.
3. Generate Rust and JS dependency inventories from resolved locks; verify transitive licenses, exceptions, bundled native libraries/assets, and attribution requirements. Run cargo-deny/cargo-audit and an applicable JS audit; build SBOM (e.g. CycloneDX). No unsupported assertion that all dependencies are MIT or free of vulnerabilities.
4. Verify upstream file provenance, including any OpenUsage-derived material; avoid upstream branding, names and release assets.
5. Keep TokenMeter's own license decision pending owner approval. Recommend MIT for independent contributions if future open-source distribution is desired, otherwise retain private ownership and satisfy third-party notices regardless.
6. Use independent app IDs, signing keys, update manifests and release endpoints; no secrets in source. Review provider terms again before release. This is technical licensing guidance, not a formal legal opinion.

## Risk register and controls

| Risk | Severity | Control / exit gate |
|---|---|---|
| Unapproved Claude OAuth access | High | Block auth reuse; local-only/manual fallback until authorized quota interface confirmed |
| Undocumented Codex endpoint or quota mutation | High | Supported app-server read-only method; never call reset/consume endpoints |
| Raw prompt, response or credential exposure | High | Allowlisted metadata, bounded parsing, redacted errors, synthetic secret canaries, no source log export |
| Wrong account attribution / refresh collision | High | Explicit account scope, no credential refresh/writeback by TokenMeter, account-isolated state |
| Token double-counting or missing data as zero | High | Event provenance, nullable counters, provider-specific semantics, fixture reconciliation |
| License or supply chain issue | High | Pinned sources, notices, SBOM, vulnerability and license gates before reuse |
| Cross-platform path, keyring and tray behavior | Medium | Windows/macOS/Linux tests; handle absent Secret Service/tray, WSL/remote paths explicitly |
| Local gateway exposes model or records bodies | High | Opt-in loopback only, no prompt persistence, bounded streaming, no remote binding by default |
| Misleading energy attribution | High | Distinguish GPU/CPU/wall scopes, gaps, model-specific uncertainty, provider vs user bill |
| Upstream changes | Medium | Isolated adapters, schema version and contract tests, no automatic upstream merges |

## Follow-on validation / issue handoff

- TM-002: confirm independent core, nullable provenance model and conditional Claude quota requirement; owner reviews recommendation.
- TM-004: build a minimal independent Tauri + React app across all three OSes; do not fork. CI and installer smoke tests, Linux fallback, no upstream updater.
- TM-005: define normalized event IDs, account/host scope, cache/read/write and reasoning semantics, quota snapshot with stale status, transactional import cursor and dedup.
- TM-006: validate sanitized Claude log parsing with synthetic and consented real samples; document quota limitation and only implement officially permitted method.
- TM-007: validate Codex log parsing and documented app-server read-only quota retrieval; test version and auth modes, not backend credential reuse.
- TM-008/009: implement local API/gateway collectors independently; streaming usage, bypass caveats and privacy.
- TM-010: local power sensor feasibility with scope and confidence.
- Before copying any code: perform isolated extraction spike (no real credentials), dependency and license review, compare against fresh parser, run synthetic fixtures and check no prompt/secret persistence. If extraction is not materially simpler, use clean implementation.

## Acceptance status

The alternatives, root license obligations, policy/security risks and recommended direction are documented. The owner approved the strategy in [ADR-001](ADR-001-SELECTIVE-REUSE.md). The owner subsequently authorized closure of TM-003 evaluation and transfer of the mandatory gate to [TM-011](https://github.com/b2mustang/TokenMeter/issues/11); this report and strategy approval are not permission to copy code. No application source, repository visibility, or project license was modified.

## References

- [Upstream pinned source](https://github.com/deviffyy/OpenQuota/tree/0b21b354e1a0a3f65d78900ec244c43f581542e2)
- [Rust manifest](https://github.com/deviffyy/OpenQuota/blob/main/src-tauri/Cargo.toml), [frontend manifest](https://github.com/deviffyy/OpenQuota/blob/main/package.json)
- [Provider abstraction](https://github.com/deviffyy/OpenQuota/blob/0b21b354e1a0a3f65d78900ec244c43f581542e2/src-tauri/src/providers/mod.rs), [log cache](https://github.com/deviffyy/OpenQuota/blob/0b21b354e1a0a3f65d78900ec244c43f581542e2/src-tauri/src/providers/log_usage.rs), [pricing](https://github.com/deviffyy/OpenQuota/blob/0b21b354e1a0a3f65d78900ec244c43f581542e2/src-tauri/src/pricing/rates.rs)
- [Upstream Claude documentation](https://github.com/deviffyy/OpenQuota/blob/main/docs/providers/claude.md), [Codex documentation](https://github.com/deviffyy/OpenQuota/blob/main/docs/providers/codex.md), [releases](https://github.com/deviffyy/OpenQuota/releases)
- [Anthropic legal and compliance](https://code.claude.com/docs/en/legal-and-compliance), [consumer terms](https://www.anthropic.com/legal/consumer-terms)
- [OpenAI Codex App Server](https://learn.chatgpt.com/docs/app-server)
- TokenMeter [PRD](PRD.md), [Architecture](ARCHITECTURE.md), [Backlog](BACKLOG.md), [TM-003](https://github.com/b2mustang/TokenMeter/issues/3)

## Owner decision update — 2026-11-28

The conditional quota recommendation is superseded by the approved PRD: automatic Claude subscription quota via an authorized interface is mandatory before MVP release. Manual entry or log-only coverage cannot pass that gate. TM-011 now owns pre-reuse validation; the evaluation itself is complete. No code has been imported.