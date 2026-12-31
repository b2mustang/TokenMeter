# TokenMeter

**Every token. Every watt. Every dollar.**

A local-first, cross-platform monitor for cloud and local AI workloads.

Status: in development, with no release yet. The desktop can count tokens from Claude Code and Codex logs and from an Ollama or LM Studio gateway, show the allowances that Claude Code and Codex report, and measure local power where the system allows it. It shows your subscriptions, the same tokens at API list prices, local electricity and cloud electricity by your own assumption next to each other, without adding them up. It can keep collecting in the background and alert you when an allowance reaches a level that you choose. Every source is off until you turn it on. Tests use synthetic data; the validation documents in `docs` say what has been checked against real tools.

- Desktop: Windows, macOS, Linux; Tauri 2, Rust, React, TypeScript, SQLite.
- Initial providers: Claude Code, OpenAI Codex, Ollama and LM Studio.
- No subscriptions or advertising planned; mobile and cloud sync deferred.

The [user guide](docs/USER_GUIDE.md) explains how to set it up.

Read [requirements](docs/PRD.md), [architecture](docs/ARCHITECTURE.md), [energy methodology](docs/ENERGY_METHODOLOGY.md), [test plan](docs/TEST_PLAN.md), [coverage, security and licenses](docs/COVERAGE_AND_SECURITY.md), [roadmap](ROADMAP.md) and [first sprint](docs/BACKLOG.md).

License decision pending; do not incorporate third-party code without reviewing its license and retaining applicable notices.
