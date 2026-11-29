# Sprint 1 — initial issues

| ID | Priority | Milestone | Title | Dependencies | Acceptance criteria |
|---|---|---|---|---|---|
| TM-001 | P0 | M1 | Initialize private repository | None | Personal owner; private; main branch; planning docs committed |
| TM-002 | P0 | M1 | Establish requirements and architecture | TM-001 | PRD, scope, interfaces and decisions reviewed |
| TM-003 | P0 | M1 | Evaluate OpenQuota and licensing | TM-001 | Compare reuse vs clean implementation; document license, notices, policy and security risks |
| TM-004 | P0 | M1 | Establish cross-platform builds | TM-002, TM-003 | CI compiles and tests a minimal Tauri app on all three OSes |
| TM-005 | P0 | M1 | Define unified data model | TM-002 | Schema handles nulls, cache semantics, provenance, quota and deduplication; tests pass |
| TM-006 | P0 | M2 | Validate Claude Code collection | TM-003, TM-005 | Real sanitized log sample and supported quota retrieval; gaps documented |
| TM-007 | P0 | M2 | Validate Codex collection | TM-003, TM-005 | Real sanitized log sample and supported quota retrieval; gaps documented |
| TM-008 | P0 | M3 | Validate Ollama collection | TM-005 | Input/output counters match sample API responses; streaming and bypass caveats documented |
| TM-009 | P0 | M3 | Validate LM Studio collection | TM-005 | Input/output counters match sample API responses; streaming and bypass caveats documented |
| TM-010 | P1 | M4 | Hardware telemetry proof of concept | TM-002 | Supported sensor sampled, synthetic integration tested, unsupported platforms flagged |

Issue IDs are project identifiers, not assigned GitHub issue numbers. Milestones and issues have not been created remotely.
