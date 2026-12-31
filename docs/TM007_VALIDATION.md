# Codex collection and validation

`tokenmeter-codex` maps an explicitly selected Codex session file onto the TM-005 usage store. It reads numeric usage, the provider's response ID, a plain model code and the record time. Response IDs are stored only as keyed digests. Account limits are a separate capability, described below.

## Record types

| Record | Meaning | Use |
| --- | --- | --- |
| `token_usage_record` | Usage of one completed response, with its response ID | Imported |
| `event_msg` / `raw_response_completed` | Exact usage of one completed response, kept by a parent session for its reviewer threads | Imported under the same response ID |
| `event_msg` / `token_count` | Running session totals that can be accumulated, estimated or replayed | Counted for coverage only |

The first two overlap: a reviewer thread's response can appear in its own file and in its parent's file. The response ID identifies the event, so a copy never adds usage. All files of one profile must share one collection source for this to work.

The meanings come from the field and type descriptions in [openai/codex `protocol.rs`](https://github.com/openai/codex/blob/main/codex-rs/protocol/src/protocol.rs). No upstream source was imported.

## Compressed sessions

Codex compresses a session about a week after its last use, from `.jsonl` to `.jsonl.zst`, and restores the same bytes when the session continues. TokenMeter treats both forms as one file:

- Reading continues at the position where it stopped, whatever the form. If both forms exist for a moment, the plain one is read.
- The text is unpacked in memory, in pieces, and never written to a file. A file that stands for more than 4 GiB of text is refused.
- TokenMeter remembers the size of an archive that it has read to the end, and does not open it again while the size stays the same.
- A damaged archive is shown as an unreadable file. The complete batches of up to 1,024 lines before the damage stay counted.

The behavior was read on 2026-12-30 in the public source of Codex (`codex-rs/rollout`). No source was copied. Tests use a file made with the original zstd library 1.5.7 that has several frames, and synthetic sessions that are compressed, continued and damaged. Nine deliberate breakages of this code were all noticed. Five million randomly damaged archives were read without a crash, in up to 4 milliseconds each. That test is not in the repository. Archives written by Codex itself were read in the [comparison with real sessions](#comparison-with-real-sessions). The optional checksum in an archive is not compared.

The decoder is `ruzstd` 0.9.1 (MIT, written in Rust, without further dependencies). The OSV database listed no advisory for this version on 2026-12-30.

## Counting semantics

`codex_inclusive_v1` treats cached input and cache writes as parts of input, and reasoning as a part of output. The canonical total is input plus output.

- OpenAI describes the cached, cache-write and reasoning counts as [breakdowns of input and output](https://github.com/openai/openai-python/blob/main/src/openai/types/responses/response_usage.py), and [bills reasoning as output](https://developers.openai.com/api/docs/guides/reasoning).
- On 2026-12-30, with the owner's consent, a structure-only check read local session files written by 0.171.0-alpha, 0.179.0-alpha, 0.179.0 and 0.180.0-alpha on Windows x64. It printed field names, types and match counts. In every per-response record, the reported total equaled input plus output, cached input did not exceed input, and reasoning did not exceed output. Every response found under both record types had identical usage.
- Every observed cache-write count was zero. The mapping of nonzero cache writes rests on the documentation alone.
- `last_usage_includes_reasoning` describes the context estimate in `token_count`. It says nothing about per-response output and is not used.

## Comparison with real sessions

On 2026-12-31, with the owner's consent, TokenMeter read all Codex sessions of one Windows x64 computer into a temporary database, which was then deleted. Only counts and totals were printed. The owner's numbers are not recorded here.

- A second count, written separately in Python, gave the same number of requests and the same input, cached input, output, reasoning and total tokens. More than half of the files were archives written by Codex. The second count also read the lines over 1 MiB, so none of them held usage.
- Codex's own running totals are an independent reference. In most sessions the running total equaled the sum of the requests exactly. The other sessions differ for these reasons:
  - The running total leaves out the requests of the automatic reviewer. TokenMeter counts each of them once, also when two files hold it.
  - It is lower in some sessions in which Codex compacted the conversation. The size and number of the differences suggest that it leaves out compaction requests. This was not confirmed in the source of Codex.
  - A session that continues another one starts with the running total of the earlier one. Each total carried over this way was found in another file, together with the requests behind it.
- The sessions without per-response records held about 0.1% of the tokens. TokenMeter lists these files as a gap. One of them belonged to a session whose usage was counted from another file, so the number of listed files can be slightly too high.

No cache write other than zero occurred, and no other computer or operating system was checked.

## Account limits

The user can let TokenMeter ask the installed Codex for its current limits. This is a separate opt-in. The interface is the documented [Codex App Server](https://learn.chatgpt.com/docs/app-server) over standard input and output.

- For each reading TokenMeter starts `codex app-server`, introduces itself as `tokenmeter`, sends `account/rateLimits/read` once and closes the input, which ends the server. It sends no other account request. In particular it never signs in or out, asks for a token refresh or uses a reset credit.
- Codex uses its own sign-in. TokenMeter does not read it. The reply also names the account, plan and credits; these fields are not parsed. Error texts and the server's error output are not read.
- Each window keeps its limit name, percentage, length and reset time. Codex reports the reset in Unix seconds. A reply with a value outside the documented form is rejected as a whole.
- Readings stay in memory. They are out of date after 15 minutes or once the window has been reset. If Codex refuses the request, which it does when it is signed out, the earlier reading is dropped, because another account may be active.
- A reading happens about every 5 minutes, and less often after failures, up to once an hour. Time that the computer sleeps counts too, so an overdue reading happens right after waking. These values are provisional.
- The program is looked up in the absolute folders of `PATH`, in `~/.local/bin`, `/opt/homebrew/bin` and `/usr/local/bin` on macOS and Linux, and in `%LOCALAPPDATA%\OpenAI\Codex\bin` on Windows. The Windows folder was found on one computer and is not documented.

Checked on 2026-12-30 with Codex 0.167.0-alpha.3.2 on Windows x64, signed out and with an empty settings folder: the generated schema has the fields used here, the server answers the request with error -32600, and it ends when its input closes. The ignored test `the_installed_codex_understands_the_request` repeats this. On 2026-12-31, with the owner's consent, the same code read the limits of the signed-in account once on this computer. It returned a 5-hour and a 7-day window in about 2 seconds, and the owner confirmed that the percentages and reset times matched those that Codex shows. The values are not recorded here. A reset, an account with more than one limit and a change of account have not been observed live.

Credits and spending limits are not shown. An account that has only those appears without limits.

## Coverage and gaps

- Some session files hold `token_count` totals and no per-response records. The importer reports them through `session_totals` and imports nothing, so their usage is missing from totals.
- Upstream calls `token_usage_record` best-effort. A response that was never recorded cannot be recovered here.
- Lines over 1 MiB are passed over unparsed and counted as `oversized`. Real files contain far longer lines, all of which held conversation content in the checked sample.
- Ordinary ChatGPT usage, cloud tasks and other computers leave no records here.

## Acceptance evidence still needed

Issue #7 stays open. The reconciliation of real sessions and the comparison of the limits are done on Windows x64. Both are still needed on Linux x64 and macOS arm64.
