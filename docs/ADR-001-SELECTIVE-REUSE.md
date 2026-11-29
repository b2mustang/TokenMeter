# ADR-001 — Independent architecture with conditional selective reuse

**Status:** Accepted by project owner, 2026-11-28 (US Central).  
**Decision record:** [TM-003](https://github.com/b2mustang/TokenMeter/issues/3) and [OpenQuota evaluation](OPENQUOTA_EVALUATION.md).

## Context and decision

TokenMeter must support Windows, macOS and Linux, cloud subscription tracking, local inference and hardware/energy analytics, with mobile deferred. Adopt an independent Tauri 2 / Rust / React / TypeScript / SQLite architecture. Keep the domain core separate from Tauri. Do not fork OpenQuota. Selectively adapt its local log parsers, test fixtures or narrowly scoped utilities only after they pass the pre-reuse gate and offer demonstrable value relative to independent implementation. Use upstream designs as references without inheriting its frontend, authentication clients, updater, brand or unrelated providers. Prefer documented, permitted provider interfaces and read-only behavior.

This approval is for the strategy, **not** permission to import any upstream code, approve a specific library, choose TokenMeter's own license, or enable subscription credential reuse. Automatic Claude quota is mandatory for MVP release under the approved PRD and remains subject to authorized access; unsupported metrics must be displayed as unavailable.

## Mandatory gate — before any third-party source is incorporated

- [ ] Pin exact upstream revision, file list and provenance, including any inherited third-party material.
- [ ] Verify license compatibility and full notices; prepare THIRD_PARTY_NOTICES.md and distribution attribution.
- [ ] Review the dependency closure and resolved licenses, vulnerability findings, and necessary mitigations; capture SBOM for integrated dependencies.
- [ ] Evaluate extraction in an isolated environment against a fresh implementation; record why adaptation saves effort or improves correctness.
- [ ] Run synthetic parser/contract tests for duplicates, partial writes, missing counts, cache semantics, reasoning semantics, account scope and malformed input.
- [ ] Verify privacy with synthetic canaries: no prompts, responses, secrets, or unnecessary path/account details persisted or exported.
- [ ] Review OS-specific dependencies and portability. No live credentials in the extraction spike; do not adopt upstream OAuth/refresh clients, quota mutation or updater configuration.
- [ ] Record component-specific pass/fail evidence and owner review before merging imported source into TokenMeter.

A failed gate means implement the affected component independently or defer it. A component can be rejected without blocking independently written code. Owner decision: the mandatory gate is tracked in [TM-011](https://github.com/b2mustang/TokenMeter/issues/11); TM-003 evaluation can close. TM-011 blocks imported source only, not independently authored development. The gate cannot be bypassed by creating a fork, copying snippets, or importing via a package.

## Consequences

We preserve architectural control and avoid importing authentication and release coupling, but accept additional extraction and verification effort. No upstream code has been imported by this decision. Future changes require a superseding ADR. The [TM-002 review](TM002_REQUIREMENTS_REVIEW.md) identifies remaining design decisions separately.
