# Product requirements — v0.1.0

**Status:** Owner-approved baseline (2026-11-28, US Central). See [TM-002 review](TM002_REQUIREMENTS_REVIEW.md) and [ADR-001](ADR-001-SELECTIVE-REUSE.md).

## Objective

Make AI resource usage visible across cloud subscriptions and local inference without requiring a hosted service or storing conversation contents. Deliver one complete desktop MVP; engineering spikes and incremental internal builds are permitted but do not constitute a separate MVP release.

## Target platforms

Windows x64, Linux x64 and macOS Apple Silicon (arm64). Declare supported OS/runtime versions and Linux desktop limitations after validation. Intel macOS and other architectures are deferred. Mobile and cloud sync are deferred.

## Functional requirements

| ID | Requirement | Release acceptance |
|---|---|---|
| FR-01 | Claude Code token history and automatic Claude subscription quota tracking | Authorized read-only integration retrieves current provider-reported quota, reset information where exposed and timestamp without manual entry; verify against official user-visible quota on supported targets. Manual quota entry is not a substitute for release. |
| FR-02 | Codex token history and quota tracking | Collect sanitized local logs and use documented permitted quota interfaces where supported; reconcile with provider displays. |
| FR-03 | Unified usage history | Input, output, cache and reasoning counts where exposed, with semantics and provenance; deduplicated provider/model/time summaries, no unknown-to-zero substitution. |
| FR-04 | Ollama and LM Studio collection | Support opt-in localhost gateway and supported logs/APIs. Reconcile streaming and non-streaming metadata; identify cancellations, missing counters and traffic bypass. |
| FR-05 | Local hardware telemetry | Report supported scoped GPU/CPU/system measurements and integrated energy, coverage and quality; no false wall-power attribution. |
| FR-06 | Cloud energy estimation | Model-specific research-based ranges and documented assumptions; unknown models remain unavailable unless a labeled user assumption exists. |
| FR-07 | Electricity pricing | Independently configurable local bill and cloud/data-center assumed rates; preserve currency, effective date and calculation provenance. Do not portray provider cost as a user charge. |
| FR-08 | Cost overview | Separate subscription amounts, API-equivalent estimates, local electricity estimates and provider electricity estimates. |
| FR-09 | Desktop experience | Dashboard, provider configuration, history, manual refresh, background collection, tray quick view or documented Linux fallback, configurable quota notifications and collector pause. |
| FR-10 | Data management | SQLite, restart persistence, deduplication, sanitized CSV/JSON export and user-controlled history deletion. |
| FR-11 | Privacy and security | Explicit collection consent, least privilege, no raw prompts/responses/secrets in logs, storage or exports. OS credential store for app-owned secrets if needed. No third-party credential harvesting, unsupported auth, quota mutation or system-wide interception. |
| FR-12 | Distribution | Installable complete MVP for all three approved targets; tests and capability coverage matrix, security and license review. |
| FR-13 | Task statistics | The user names a task, starts and stops it, and can continue it later. TokenMeter reports the tokens, models, API estimate and measured local energy recorded on that computer in between, also as an export, and says that other work at the same time is included. |
| FR-14 | Company reports | Off until someone turns it on. In a closed network, each installation reports its token counts per day and model under a name entered in Settings, and one TokenMeter shows them by person and model. No prompts, replies, paths or account identifiers. First through a shared folder, then through a report server inside the network. |
| FR-15 | Shared model server | A TokenMeter in front of the company's own Ollama or LM Studio server counts tokens by person through personal access keys. |

FR-13 to FR-15 were added by the owner on 2026-12-31. The owner has not decided whether v0.1.0 waits for them, so they are not release gates yet.

## Coverage rules

Coding-tool logs do not prove entire Claude or ChatGPT account token history. Display source and coverage; no browser scraping or session credential reuse. Quota units may be percent, credits or tokens; do not fabricate an absolute remaining token count. Expose stale, unsupported, unconfigured, permission denied and error status instead of zero. A stale or unavailable Claude quota is a legitimate runtime state but does not satisfy initial release acceptance.

Local collection is opt-in, loopback-only and limited to approved sources; no automatic interception. No prompt/response storage.

The owner approved two exceptions to loopback-only on 2026-12-31, both for closed networks: the report server (FR-14) and the gateway in front of a shared model server (FR-15). Neither is part of the desktop's default behavior. Someone has to set each one up on purpose, every person needs an own key, and traffic must not cross the network unprotected without an explicit choice. The desktop's own gateways stay on loopback.

## Release gates — all mandatory

- **RG-01 (P0): Automatic Claude subscription quota tracking** via documented or explicitly provider-authorized, read-only method. Demonstrate automatic refresh, account attribution, reset data where exposed, failure/backoff and accuracy. If no permissible method exists, keep the MVP release blocked and escalate to the owner; never bypass policies or silently substitute manual entry.
- RG-02: Build and test the complete MVP on Windows x64, Linux x64 and macOS arm64; document per-provider and telemetry coverage and installer smoke tests.
- RG-03: Verify local collectors, idempotent storage, energy/rate calculations, history, exports, tray/fallback and notifications; pass privacy/security tests.
- RG-04: Complete component-specific third-party validation under ADR-001 and [TM-011](https://github.com/b2mustang/TokenMeter/issues/11) before integrating any upstream source. Record independently implemented/rejected components; no gate bypass.
- RG-05: All MVP functionality accepted; review distribution/signing and release readiness with owner before publication.

No separate feasibility release. Internal technical spikes and test builds may be performed to reduce risk.

## Deferred or open implementation choices

Mobile, cloud sync, additional providers, ordinary browser chat collection, advanced benchmarking and unsupported architectures are outside this MVP. Combining several computers and accepting network connections are allowed only as FR-14 and FR-15 describe. Project aliases, retention defaults, polling cadence, notification cooldown and signing details remain P1 implementation decisions; do not treat the review's suggested defaults as owner-approved settings. TokenMeter's own license decision remains deferred.
