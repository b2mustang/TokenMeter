# Agent instructions

Follow docs/PRD.md and docs/ARCHITECTURE.md. Work on one scoped issue at a time. Before implementation, review dependencies and acceptance criteria. Prefer documented interfaces; do not circumvent quotas or authentication. Never commit credentials, raw conversation logs, prompts or responses. Use synthetic fixtures. Preserve third-party license notices and review dependencies before reuse. Keep Rust core independent of Tauri. Add tests and report coverage gaps; never substitute fake data for live data without labeling it. Run formatting, linting and tests relevant to changes. Do not change repository visibility, publish releases or add cloud infrastructure without owner approval. Update roadmap only to reflect verified progress.

## Mandatory third-party reuse gate

Follow [ADR-001](docs/ADR-001-SELECTIVE-REUSE.md). The independent architecture is approved; source incorporation is not. Before importing any upstream component, document provenance, licenses/notices, dependency and security review, isolated extraction and test evidence, privacy and portability checks, and owner review. Do not reuse upstream OAuth/credential refresh clients, quota mutation or updater configuration. If the gate fails, implement independently or defer. See the [TM-002 review](docs/TM002_REQUIREMENTS_REVIEW.md) for proposals that are not yet approved.
