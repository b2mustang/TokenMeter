# Roadmap / preliminary PSMS

**Owner-approved delivery model:** One complete desktop MVP v0.1.0. Internal technical spikes, CI and test builds are development activities, not a separate prototype release. Dates below are planning assumptions, not commitments; re-estimate after Claude automatic quota feasibility and platform validation.

| Milestone | Preliminary window | Exit gate | Dependencies |
|---|---|---|---|
| M1 Foundation | Week 1 | Repo, approved requirements/architecture, CI, unified schema; component reuse gate tracked separately | None |
| M2 Cloud AI | Weeks 2–3 | Claude Code/Codex usage and authorized automatic Claude subscription quota verified; coverage documented | M1; TM-011 before any imported source |
| M3 Local AI | Weeks 3–4 | Ollama and LM Studio opt-in gateway and supported logs/APIs verified | M1 |
| M4 Energy | Weeks 4–6 | Local scoped telemetry, cloud ranges, independently configurable local/cloud rates | M1; M2/M3 for integration |
| M5 Dashboard | Weeks 3–7 | Complete dashboard, history, tray/fallback, notifications, export and privacy controls | M1; M2–M4 for completion |
| M6 Release | Weeks 7–8 (conditional) | Integrated complete MVP, installers and tests on Windows x64, Linux x64, macOS arm64; all PRD release gates, security and license review | M2–M5; RG-01 mandatory |
| M7 Closed networks | Not scheduled | Company reports through a shared folder and a report server, and token counts by person on a shared model server | M5; the owner decides whether v0.1.0 waits for it |

**Release blocker:** Automatic Claude quota through a permitted interface is mandatory. If unavailable, release date remains uncommitted and escalation to owner is required. No manual-only replacement or policy bypass.

See [backlog](docs/BACKLOG.md) and [PRD](docs/PRD.md). TM-011 blocks incorporation of upstream components, not independently authored work. Mobile, cloud sync and additional providers remain deferred.
