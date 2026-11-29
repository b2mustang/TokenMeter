# Architecture — proposed

Tauri desktop shell / React + TypeScript UI -> typed Tauri commands -> Rust core -> SQLite.

Core modules: providers, storage, telemetry, energy, pricing, analytics. Keep core independent of Tauri so a CLI and future mobile companion can reuse the data model.

Provider adapters expose capability discovery, quota snapshot, usage import, collection status and normalized events. Use documented interfaces first. Validate authentication permissions, provider policies, and stability before using any unofficial interface; never bypass access limits. Evaluate OpenQuota and other MIT candidates before selecting a foundation. Do not copy until licensing review is complete.

Usage event fields: stable source event ID, provider, model, source, timestamp UTC, host ID, optional project ID, input/output/cache-read/cache-write tokens (nullable), inference duration, provenance and coverage. Define cache semantics per provider to prevent double counting. Deduplicate by source and stable ID; transactional import cursors. Quota snapshots: metric type, window, remaining fraction or absolute units when available, reset time, observed time, source, stale/error state.

Local inference: optional loopback-only gateway forwarding streaming requests to user-configured Ollama/LM Studio; preserve request/response semantics, capture only usage metadata, handle disconnects and missing final counters. No automatic system-wide interception. Hardware sampling adapters detect supported devices and permissions; provide explicit scope (GPU, CPU, whole system), timestamp, watts and quality flag.

Security: least privilege, no credential transfer between devices, no prompt logging, loopback binding by default, sanitize errors and exports. Keep future sync optional; no backend in MVP.

CI: build/test on Windows, macOS, Linux; document signing/notarization before public distribution. Separate release artifacts by target architecture. SQLite migrations and tests use synthetic fixtures.
