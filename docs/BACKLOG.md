# Initial development backlog — owner-approved baseline

| ID / GitHub issue | Priority | Milestone | Title | Dependencies | Acceptance criteria |
|---|---|---|---|---|---|
| [TM-001 #1](https://github.com/b2mustang/TokenMeter/issues/1) | P0 | M1 | Initialize private repository | None | Personal owner; private; main branch; planning docs committed |
| [TM-002 #2](https://github.com/b2mustang/TokenMeter/issues/2) | P0 | M1 | Establish requirements and architecture | TM-001 | Reviewed, owner decisions recorded and baseline docs updated |
| [TM-003 #3](https://github.com/b2mustang/TokenMeter/issues/3) | P0 | M1 | Evaluate OpenQuota and licensing | TM-001 | Evaluation and strategy approved; mandatory validation moved to TM-011 |
| [TM-004 #4](https://github.com/b2mustang/TokenMeter/issues/4) | P0 | M1 | Establish cross-platform builds | TM-002, TM-003 | Independent Tauri app compiles/tests on Windows x64, Linux x64, macOS arm64 |
| [TM-005 #5](https://github.com/b2mustang/TokenMeter/issues/5) | P0 | M1 | Define unified data model | TM-002 | Nullable counters, semantics, scope, provenance, quota and deduplication; independent rate series |
| [TM-006 #6](https://github.com/b2mustang/TokenMeter/issues/6) | P0 | M2 | Validate Claude Code and automatic quota | TM-003, TM-005; TM-011 before reused code | Authorized automatic subscription quota is mandatory release gate; reconcile real sanitized logs and quota; failure blocks release |
| [TM-007 #7](https://github.com/b2mustang/TokenMeter/issues/7) | P0 | M2 | Validate Codex collection | TM-003, TM-005; TM-011 before reused code | Real sanitized logs and supported quota retrieval; gaps documented |
| [TM-008 #8](https://github.com/b2mustang/TokenMeter/issues/8) | P0 | M3 | Validate Ollama collection | TM-005 | Opt-in loopback gateway and supported logs/APIs; streaming/bypass/privacy tested |
| [TM-009 #9](https://github.com/b2mustang/TokenMeter/issues/9) | P0 | M3 | Validate LM Studio collection | TM-005 | Opt-in loopback gateway and supported logs/APIs; streaming/bypass/privacy tested |
| [TM-010 #10](https://github.com/b2mustang/TokenMeter/issues/10) | P1 | M4 | Hardware telemetry proof of concept | TM-002 | Scoped supported sensor and synthetic energy integration; gaps flagged; independent local/cloud rate validation |
| [TM-011 #11](https://github.com/b2mustang/TokenMeter/issues/11) | P0 | M1 | Mandatory pre-reuse component validation | TM-003 | ADR-001 evidence and owner review before each source import; reject or implement independently if gate fails |
| TM-012 | P1 | M5 | Task statistics (FR-13) | TM-005 | Start, stop, continue and delete a named task; usage by model, API estimate and local energy per task; export; limits of time-based counting stated |
| TM-013 | P1 | M7 | Company reports through a shared folder (FR-14) | TM-012 | Opt-in report under an entered name; one file per installation, never counted twice; bounded, validated reading; view and export by person and model |
| TM-014 | P1 | M7 | Report server in the network (FR-14) | TM-013 | Separate program; personal keys; protected transport; same report format and view |
| TM-015 | P1 | M7 | Shared model server (FR-15) | TM-008, TM-009, TM-014 | Counts by personal key in front of Ollama or LM Studio; keys never reach the model server; no prompt or reply kept |
| TM-016 | P1 | M7 | Packages of the server | TM-014, TM-015 | Windows installer and Debian package; service with an own account; nothing runs or listens before the setup; update and removal keep the data; notices included; tested in CI |

Dependencies are issue-body references and conditional gates, not native GitHub blocking relationships. TM-011 is not a blanket blocker for independent development. Milestone identifiers are planning labels; native milestones have not been created. TM-012 to TM-016 come from the owner's requests of 2026-12-31 and have no GitHub issues yet. The backlog covers initial work, not every task needed for the complete MVP. See [PRD](PRD.md) for release acceptance and [roadmap](../ROADMAP.md) for later milestones.
