# Codex collection and validation

`tokenmeter-codex` maps an explicitly selected Codex session file onto the TM-005 usage store. It reads numeric usage, the provider's response ID, a plain model code and the record time. Response IDs are stored only as keyed digests. Account limits are a separate capability.

## Record types

| Record | Meaning | Use |
| --- | --- | --- |
| `token_usage_record` | Usage of one completed response, with its response ID | Imported |
| `event_msg` / `raw_response_completed` | Exact usage of one completed response, kept by a parent session for its reviewer threads | Imported under the same response ID |
| `event_msg` / `token_count` | Running session totals that can be accumulated, estimated or replayed | Counted for coverage only |

The first two overlap: a reviewer thread's response can appear in its own file and in its parent's file. The response ID identifies the event, so a copy never adds usage. All files of one profile must share one collection source for this to work.

The meanings come from the field and type descriptions in [openai/codex `protocol.rs`](https://github.com/openai/codex/blob/main/codex-rs/protocol/src/protocol.rs). No upstream source was imported.

## Counting semantics

`codex_inclusive_v1` treats cached input and cache writes as parts of input, and reasoning as a part of output. The canonical total is input plus output.

- OpenAI describes the cached, cache-write and reasoning counts as [breakdowns of input and output](https://github.com/openai/openai-python/blob/main/src/openai/types/responses/response_usage.py), and [bills reasoning as output](https://developers.openai.com/api/docs/guides/reasoning).
- On 2026-12-30, with the owner's consent, a structure-only check read local session files written by 0.171.0-alpha, 0.179.0-alpha, 0.179.0 and 0.180.0-alpha on Windows x64. It printed field names, types and match counts. In every per-response record, the reported total equaled input plus output, cached input did not exceed input, and reasoning did not exceed output. Every response found under both record types had identical usage.
- Every observed cache-write count was zero. The mapping of nonzero cache writes rests on the documentation alone.
- `last_usage_includes_reasoning` describes the context estimate in `token_count`. It says nothing about per-response output and is not used.

## Coverage and gaps

- Some session files hold `token_count` totals and no per-response records. The importer reports them through `session_totals` and imports nothing, so their usage is missing from totals.
- Upstream calls `token_usage_record` best-effort. A response that was never recorded cannot be recovered here.
- Codex compresses older sessions to `.jsonl.zst`. These files are not read.
- Lines over 1 MiB are passed over unparsed and counted as `oversized`. Real files contain far longer lines, all of which held conversation content in the checked sample.
- Ordinary ChatGPT usage, cloud tasks and other computers leave no records here.

## Acceptance evidence still needed

Issue #7 stays open. It needs a consented reconciliation of one real file against known usage, Linux x64 and macOS arm64 samples, and validated account limits.
