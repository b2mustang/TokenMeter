# Initial test plan

- Claude Code and Codex: compare sanitized log counts and supported quota snapshots against provider displays; document unavailable ordinary chat usage and stale quota behavior.
- Ollama and LM Studio: run non-sensitive sample requests, compare final response usage against collected counts; test streaming and non-streaming, canceled requests and traffic bypassing the gateway.
- Storage: import identical fixtures twice, restart, simulate partial logs and cache semantics; confirm no duplicate totals and correct UTC boundaries.
- Telemetry: detect supported sensors on each OS; simulate missing permission and missing sensors; validate integration against known synthetic power trace and optionally external meter.
- Energy: 100 W for one hour = 0.1 kWh; unknown models remain unavailable; no overlapping scope totals; electricity price changes preserve historical assumptions.
- Privacy: inspect database, logs and export for synthetic secret/prompt markers; ensure none persist. Check gateway binds only to loopback by default.
- CI: compile and test on Windows, macOS and Linux; smoke test packaged UI on each. Record OS, model/runtime version and coverage for every test.
