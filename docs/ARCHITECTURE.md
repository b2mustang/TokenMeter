# Architecture — approved baseline

**Status:** Owner-approved direction, 2026-11-28 (US Central). [ADR-001](ADR-001-SELECTIVE-REUSE.md) governs reuse; [PRD](PRD.md) governs release gates. Detailed contracts below are engineering baseline for refinement in implementation issues.

## Layers and ownership

Tauri 2 desktop shell / React + TypeScript UI -> validated typed IPC -> independent Rust core -> SQLite. Target Windows x64, Linux x64, macOS arm64. Desktop composition root owns scheduling, tray, notifications and platform integration. Core modules: domain, providers, ingestion, storage, telemetry, energy, pricing and analytics. Keep core independent of Tauri for later CLI/mobile use. No cloud backend in MVP.

## Provider boundaries

- CapabilityDescriptor, UsageEvent batches, QuotaSnapshot and CollectorStatus are separate contracts. Provider/account/source scope, runtime version, timestamps and provenance are explicit. Prefer documented and permitted interfaces, read-only actions.
- Claude Code: consented local log history plus **mandatory automatic subscription quota integration for MVP release**. Determine a documented or explicitly provider-authorized method; no upstream OAuth/refresh client reuse, credential harvesting, spoofing, quota mutation or bypass. Manual snapshots cannot satisfy release gate RG-01. If authorization is unavailable, the release remains blocked; escalate to owner.
- Codex: consented local logs and documented app-server read-only quota interface where supported; validate version/account compatibility. Ordinary chat coverage is not assumed.
- Ollama / LM Studio: supported logs/APIs plus explicit opt-in localhost gateway. Preserve streaming/non-streaming and cancellation semantics. Record only permitted usage metadata; missing final counters unknown; bypassed requests not counted.
- Gateway: loopback only, authenticated or equivalently isolated, approved upstream configuration, bounded input/streaming, no arbitrary proxy targets or credential forwarding to unintended hosts. No remote binding or automatic interception. No prompt/response body retention.
- Closed networks (FR-14 and FR-15, owner decision of 2026-12-31): one report format for every way of reporting. An installation or server writes one report file per person or computer, and a reader adds them up. `tokenmeter-report` holds this format and depends on no other crate of the project. `tokenmeter-remote` has the connection code and the client for the server. A shared folder needs no server. The report server and the shared gateway are a separate program without a window, so the desktop never listens on the network. The shared gateway is the same code as the desktop's gateways, with its additions behind the feature `shared` of `tokenmeter-gateway`, which the desktop does not use.

## Data and persistence contracts

UsageEvent: schema/version, provider/source/account scope, host, stable event ID, event and observation timestamps UTC, model, optional project alias, nullable input/output/cache read/cache write/reasoning tokens, provider-reported total, counting semantics version, duration, provenance/coverage/status. Never sum categories until provider-specific inclusion rules are defined. No raw payload. Transactional cursor plus events, bounded reads, handle truncation/rotation/partial lines, dedup across overlapping sources and reimports.

QuotaSnapshot: account/provider/window/metric, units, total/used/remaining when available, reset time, observed time, source, expiry/status. Distinguish automatic from manual data. Preserve stale last-known readings without portraying them as current.

SQLite: schema migrations, foreign keys, unique scoped event constraints, coordinated writes and tested restart persistence. Sanitized exports and user deletion. Full paths, account identifiers and secrets minimized; pseudonymous references where appropriate.

Task: a name with one or more periods, at most one of them open. Usage belongs to a task by its time, not by a reference in the event, so deleting or correcting a task never changes usage.

## Energy and pricing

Telemetry adapters detect available device sensors and permissions and report watts or energy counters, device/scope, timestamps/interval, quality and coverage. Distinguish W from Wh/kWh; handle gaps, suspend and rollover. Avoid double-counting overlapping component scopes or treating GPU power as wall power. No exact per-request attribution for shared workload.

Energy estimates reference measured scope or research methodology/version, interval, source, range and assumptions. Separate effective-dated rate series for local electricity and assumed cloud/data-center electricity, each independently configurable with currency and source. Preserve historical calculation inputs. API equivalent and subscription costs are separate from electricity. See [energy methodology](ENERGY_METHODOLOGY.md).

## Privacy, security and UI

Allowlisted metadata; bounded inert parsing; constrain user-selected source paths and unintended symlinks. No raw conversation contents or credentials in logs, DB, exports or fixtures. OS secure store for app-owned secrets only if necessary; fail closed if unavailable. No third-party credential writeback. IPC exposes typed validated DTOs and minimal commands; no arbitrary filesystem or network operation. Show observed, partial, unsupported, stale, unconfigured, permission denied and error states. Tray fallback on unsupported Linux environments. Pause/refresh controls, provider status, history, export, energy and cost screens are part of the complete desktop MVP.

## Reuse gate and delivery

Independent architecture; no full OpenQuota fork or upstream auth, branding or updater. [TM-011](https://github.com/b2mustang/TokenMeter/issues/11) tracks mandatory pre-reuse gate per ADR-001. Independently authored scaffolding, schema and providers may proceed without waiting for third-party validation; any imported source must pass gate first. Candidate rejection permits independent implementation, not unchecked reuse.

Develop complete v0.1.0 desktop MVP as one release. Internal spikes and test builds are permitted; no separate prototype release. CI compiles/tests each approved architecture; validate actual installations and capabilities on Windows x64, Linux x64 and macOS arm64. Independent signing, application identity and update endpoints if used. Release only when PRD gates pass.

Implementation details and P1 defaults (refresh, retention, project aliasing, notifications, signing) remain to be finalized in relevant issues. See [TM-002 review](TM002_REQUIREMENTS_REVIEW.md).
