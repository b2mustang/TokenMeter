# Product requirements — v0.1.0

## Objective
Make AI resource usage visible across cloud subscriptions and local inference, without requiring a hosted service or collecting conversation contents by default.

## MVP requirements
- Report supported subscription quotas, reset timestamps, and last successful refresh. Do not invent an absolute token quota where only a percentage is exposed.
- Collect input, output, and cached tokens (when exposed), grouped by provider/model/time; clearly label coverage and unknown fields.
- Support Claude Code and Codex local logs and permitted quota interfaces; support Ollama and LM Studio through documented APIs, opt-in gateway or supported logs. Traffic bypassing collection is not counted unless another integration observes it.
- Provide local power telemetry where supported, and separate estimated data center energy from local hardware energy and electricity cost.
- Display configurable electricity rates, API-equivalent cost (not actual charges), and subscription cost separately.
- Provide history, manual refresh, system tray quick view, and configurable quota alerts; tray support varies by Linux desktop.
- Store only sanitized usage metadata in local SQLite. Store credentials in OS credential stores if necessary; no prompts, responses, or secrets in history.
- Offer CSV/JSON export of sanitized records. No cloud sync or mobile app in the MVP.

## Release gate
Validated collection on each supported OS for the declared provider capabilities, documented coverage gaps, deduplication, security tests, and reproducible installers. Unsupported metrics appear unavailable, not zero.
