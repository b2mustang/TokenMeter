# TokenMeter — Codex development handoff

**Status:** Owner requested development handoff; ready to submit to Codex. This document does not assert that a Codex task has started.  
**Date:** 2026-11-28 (US Central)  
**Repository:** [b2mustang/TokenMeter](https://github.com/b2mustang/TokenMeter), private, base branch main.  
**Product:** One complete desktop MVP v0.1.0 for Windows x64, Linux x64 and macOS Apple Silicon. No separate prototype release.

## 1. Read before coding

- [AGENTS.md](../AGENTS.md), [CLAUDE.md](../CLAUDE.md)
- [Approved PRD](PRD.md), [architecture](ARCHITECTURE.md), [test plan](TEST_PLAN.md), [energy methodology](ENERGY_METHODOLOGY.md)
- [ADR-001](ADR-001-SELECTIVE-REUSE.md), [OpenQuota evaluation](OPENQUOTA_EVALUATION.md)
- [Roadmap](../ROADMAP.md), [backlog](BACKLOG.md)
- [TM-004 implementation plan](TM004_IMPLEMENTATION_PLAN.md)
- [TM-005 data model design](TM005_DATA_MODEL_DESIGN.md)
- [TM-006 Claude quota feasibility](TM006_CLAUDE_QUOTA_FEASIBILITY.md)

The approved baseline and issue acceptance criteria govern. Detailed implementation plans contain proposed engineering defaults; verify them, record deviations and escalate changes to product requirements. The current handoff is not an approval to relax release gates, copy upstream source, publish releases, or change repository visibility.

## 2. Development queue

TM-001, TM-002 and TM-003 are complete (planning only). At handoff, #4–#11 are open; inspect actual issue and `main` state again before coding. The order below is an execution recommendation, not newly imposed native GitHub dependencies. Commit to `main` in issue-scoped commits, no duplicate work. Independent research can run concurrently; coordinate shared Cargo workspace/lockfiles and interface changes.

| Stage | Issue | Work | Dependency / entry gate | Deliverable |
|---|---|---|---|---|
| 1 | [TM-004 #4](https://github.com/b2mustang/TokenMeter/issues/4) | Independent desktop foundation | #2, #3 closed | Tauri/Rust/React/TS shell, headless core, typed IPC, native CI/artifacts |
| 2 | [TM-005 #5](https://github.com/b2mustang/TokenMeter/issues/5) | Unified data model | #2 closed; coordinate foundation branch | SQLite migrations, normalized contracts, idempotent storage, rates, tests |
| P | [TM-011 #11](https://github.com/b2mustang/TokenMeter/issues/11) | Pre-reuse validation | #3 closed; required before each imported component | Provenance, notices, audit, isolated extraction, evidence/owner review |
| P | [TM-010 #10](https://github.com/b2mustang/TokenMeter/issues/10) | Hardware research/proof | #2 closed; align with #5 contract | Scoped sensor capability matrix, real supported sample where available, synthetic integration |
| 3 | [TM-006 #6](https://github.com/b2mustang/TokenMeter/issues/6) | Claude Code collection and quota | #3, #5; #11 only if reusing source | Statusline candidate, log normalization, consented native validation, RG-01 evidence |
| 3 | [TM-007 #7](https://github.com/b2mustang/TokenMeter/issues/7) | Codex collection and quota | #3, #5; #11 only if reusing source | Sanitized session history and documented app-server read-only limits where supported |
| 3 | [TM-008 #8](https://github.com/b2mustang/TokenMeter/issues/8) | Ollama collection | #5 | Opt-in localhost/API/log adapter, streaming and non-streaming tests |
| 3 | [TM-009 #9](https://github.com/b2mustang/TokenMeter/issues/9) | LM Studio collection | #5 | Opt-in localhost/API/log adapter, streaming and non-streaming tests |

P = parallel workstream, with implementation coordinated against accepted contracts. TM-006 feasibility investigation is documented and may be reviewed early; live provider implementation requires #5 contracts. Do not treat #11 as a blocker to independently written code.

## 3. Execution packets

### TM-004 — first coding task
Branch: feature/tm-004-foundation. Use existing checkout and planning documents. Create independently authored Tauri 2, Rust workspace/core, React + TypeScript/Vite, lockfiles and minimal safe typed status IPC. Implement synthetic tests and native GitHub Actions matrix: Windows x64 (windows-2025, x86_64-pc-windows-msvc), Linux x64 (ubuntu-22.04, x86_64-unknown-linux-gnu), macOS arm64 (macos-15, aarch64-apple-darwin). Verify runner availability and actual architecture, not merely runner label; document any substitution. Pin reviewed compatible versions and actions. Private internal NSIS/DEB/DMG artifacts only, no publishing credentials. Provide DEVELOPMENT.md, CI run URLs, hashes and actual test evidence. No provider/auth, database schema or telemetry features in this issue. No unapproved generated upstream source or copied OpenQuota code.

### TM-005 — next coding task
Branch: feature/tm-005-data-model, based on integrated foundation or agreed branch. Follow TM005_DATA_MODEL_DESIGN.md. Implement provider-neutral types, source/account scope, separate token events and quota snapshots, transactional cursor+event ingestion, dedup/revisions, nullable values, provenance, independent effective-dated local/cloud rates, scoped power and energy records, fixed-point cost calculations. Use synthetic tests S01–S12; test migrations, foreign keys and crash rollback. Verify dimensional arithmetic: mW × ns / 3,600,000,000 = µWh; 100 W × 1 h = 100,000,000 µWh = 0.1 kWh. Cost in microcurrency = energy_µWh × rate_microcurrency_per_kWh / 1,000,000,000. Do not double-count cache/reasoning or infer unknown values. Extend source and timestamp contracts for the statusline candidate: receipt ≠ provider measurement time, repeated payloads ≠ fresh quota; preserve account attribution uncertainty. No live collectors or actual model coefficients.

### TM-006 — highest external release risk
Branch: main. Read the feasibility report and T01/T02. Documented Claude Code statusLine JSON is a candidate for automatic event-driven quota observation. Independently authored native helper receives only allowlisted metadata, with opt-in user configuration, no network calls, no OAuth/credential access, no raw stdin retention, private bounded atomic spool, accurate status and version mapping. Support independent 5h/7d windows, missing/reset/stale handling and safe account scoping. Periodic command invocation is not documented as a new server fetch. No inference probes or automated consumption to obtain quota; no browser scraping or private endpoints. Prepare synthetic tests and consented F01–F11 native validation. Verify against official usage display on all three targets, with explicit account and freshness evidence. Confirm passive integration/provider permission where needed. If no permitted method meets required refresh/coverage, escalate: RG-01 remains unpassed and release blocked. Manual data is not a substitute.

### TM-007 — Codex
Branch: main. Verify the installed version's documented App Server read-only account/rateLimits/read interface or current documented successor and account types. Reconcile sanitized local token history and cumulative/last-event semantics with fixtures and consented normal activity. Keep account quota separate from log consumption; no private backend/OAuth refresh implementation. Preserve cache and reasoning provenance, unknown values and stale/error states. Test native target coverage. No general ChatGPT history claim.

### TM-008 and TM-009 — local inference
Branch: main. Coordinate a single narrow gateway contract before either issue modifies shared gateway modules. Use documented runtime APIs and versioned usage mappings, explicit opt-in loopback only, authenticated or equivalently isolated, approved upstreams, no arbitrary proxy or remote bind. Preserve response semantics, streaming and cancellation; missing final counters unknown; bypass requests not counted. Test privacy canaries, SSRF/rebinding/invalid upstream, duplicates, both streaming modes and native compatibility. No prompt/response logging or persistence. Treat reported context/throughput separately from token quotas.

### TM-010 — hardware telemetry
Branch: main. Research OS/vendor interfaces, licensing, driver/permission prerequisites and native coverage. Implement narrow scoped sensor discovery/sampling against TM-005 contracts, one supported real sample where available, synthetic 100 W × 1h test, monotonic time and gap/reset/rollover handling. Distinguish GPU/CPU/system-wall scopes, avoid overlapping measurements and per-request causal claims. Unsupported hardware is unavailable, not zero. No elevated privileges or third-party hardware utilities installed without consent.

### TM-011 — conditional reuse gate
Branch: main, for documentation and evaluation results only. Evaluate upstream code outside this repository and commit none of it before the gate passes. Follow ADR-001 and #11. Pin files/commits, review provenance/complete licensing and notices, dependency closure/SBOM/vulnerabilities, compare extraction vs independent implementation, synthetic parser/privacy tests, native portability, record component-level decision and owner approval before incorporation. Do not import upstream authentication, refresh/writeback, quota mutation, updater or branding. If candidate fails or extraction not worthwhile, build independently or defer. Gate continues to apply to future candidates even after issue closure.

## 4. Remaining MVP work (not yet numbered GitHub issues)

The initial backlog is not the entire MVP. After the foundation and provider contracts are reviewed, prepare scoped issues and owner review for: local energy integration and cloud model-specific research methodology/ranges (FR-05/06, T08/09); versioned pricing and cost separation including independent rate editor (FR-07/08, T10); dashboard and provider settings with observed usage/coverage, quota and freshness, history/filters, pause/refresh, background collection, tray/fallback and alerts (FR-09, T11); sanitized CSV/JSON export, delete/retention and project attribution where identifiable (FR-10/11, T07/12); integrated security, platform smoke, packaging/signing, documentation and release review (FR-12, T13–15). Retention, polling cadence, notifications, project aliases, signing and licensing defaults still need decisions in their relevant work. No invented cloud energy factors, false account-wide coverage, or combined provider/user bill. No mobile/cloud sync/general browser interception or unsupported architectures. Do not create speculative issue numbers or claim later milestone acceptance from foundation work.

## 5. Main-only / review / evidence policy

- Work only on `main`, by owner decision on 2026-12-24. Do not create feature branches or PRs. The TM-004 and TM-005 branch names above, and the branch and PR steps in section 6, describe completed work. Pull the latest `main` and check issue state first. Avoid conflicting edits to core contracts and locks. Review diffs against baseline. Keep each commit to one issue; link using "Refs #N" (not auto-close until evidence accepted). Do not force-push main.
- Run fmt, clippy, cargo tests (including headless core), npm typecheck/lint/tests/build where relevant. Run native CI on three approved targets; record exact target and platform. CI does not replace actual installation, live provider, hardware or security validation. Do not claim unavailable tests passed.
- Use synthetic fixtures in repository/CI. Live account tests require explicit consent and sanitized evidence; no credentials, raw transcripts or identifying source paths. Keep provider data read-only. Use least privilege. No paid runners, external infrastructure, user configuration edits or signing keys without authorization.
- Report for each issue: scope, files and migration/version changes, commands and actual results, CI URLs and artifacts/hashes if applicable, acceptance criterion evidence, license/security findings, limitations, blockers, and owner decisions requested. Keep issue open until acceptance verified.
- Run the relevant local checks before each commit, and fix a failed native CI run on `main` before starting other work. Owner controls release approval. No published releases or visibility changes. RG-01 through RG-05 remain mandatory; one complete desktop MVP only.

## 6. Ready-to-submit Codex task

Repository: b2mustang/TokenMeter. Base branch: main.

Implement TM-004 (GitHub Issue #4) as the first development task. Read AGENTS.md, CLAUDE.md, docs/PRD.md, docs/ARCHITECTURE.md, docs/TEST_PLAN.md, docs/ADR-001-SELECTIVE-REUSE.md, docs/TM004_IMPLEMENTATION_PLAN.md and docs/CODEX_DEVELOPMENT_HANDOFF.md. Inspect the actual branch/PR state; create or resume feature/tm-004-foundation. Implement the independently authored Tauri 2/Rust/React/TypeScript/Vite foundation, headless core, typed read-only status IPC, tests, reproducible toolchain/lockfiles and native Windows x64/Linux x64/macOS arm64 CI with private internal bundles. Follow the detailed plan; no upstream source without TM-011 validation. Do not implement TM-005 or provider integrations yet, publish releases, alter repository visibility, or access real credentials. Run available tests, open a PR referencing #4, report actual CI results and outstanding blockers. Leave the issue open pending review and verification. After acceptance, use this handoff to start TM-005 as a separate task.

**Dispatch status:** GitHub handoff prepared; owner must initiate Codex task in an available Codex environment. No Codex execution, coding, tests, or merges are asserted by this document.
