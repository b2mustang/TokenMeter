# Claude Code collection and validation

The native `tokenmeter-claude` helper accepts Claude Code's opt-in status-line callback, stores two allowance windows in a private local mailbox, and imports those receipts into the TM-005 quota store. The desktop does the same after an opt-in: it prepares the folder, shows the command to copy and displays the readings. See [Collection service and validation](SERVICE_VALIDATION.md). The steps below use the helper alone.

## Opt in for one source

1. Locate the packaged helper. It sits beside the desktop executable in the Windows installation, in `/usr/bin` on Linux, and in the app's `Contents/MacOS` directory on macOS. Use a new, absolute directory on a local disk outside synchronized folders. Its parent must already exist. Use a canonical parent path without symlinks or Windows junctions.
2. Run `tokenmeter-claude init DIR`. Save the printed source UUID. The helper creates a private directory and binds this mailbox to that source. A shared or redirected location can fail the permission checks. On Windows it creates a current-user DACL. On Unix the directory must be owned by the user with mode 0700.
3. Check your managed settings and existing status line before opting in. Use Claude Code's settings for a separate test session if your usual configuration already has a status line. Save the previous setting before any manual edit. TokenMeter leaves the settings files under your control.
4. Set the status line type to `command` and its command to the absolute helper path followed by `capture DIR SOURCE`. Use the quoting rules of the shell Claude Code actually runs. These examples show the **command value**. Replace the example UUID and every example path. Paths enclosed in single quotes here must themselves contain no single quote.

   Bash or Zsh:

   ```sh
   '/opt/TokenMeter Tools/tokenmeter-claude' capture '/home/example/.local/share/TokenMeter validation' '11111111-1111-4111-8111-111111111111'
   ```

   Windows with Git Bash:

   ```sh
   'C:/Program Files/TokenMeter/tokenmeter-claude.exe' capture 'C:/Users/Example/AppData/Local/TokenMeter validation' '11111111-1111-4111-8111-111111111111'
   ```

   Windows with PowerShell:

   ```powershell
   & 'C:/Program Files/TokenMeter/tokenmeter-claude.exe' capture 'C:/Users/Example/AppData/Local/TokenMeter validation' '11111111-1111-4111-8111-111111111111'
   ```

5. During normal, independently authenticated Claude Code activity, run `tokenmeter-claude watch DIR SOURCE` or use `read DIR SOURCE` for one snapshot. Both drain the local queue. Stop the watcher with Ctrl+C. Each profile holds at most 128 pending callbacks. A full queue rejects new writes, so drain it before resuming. Concurrent or interrupted reads can retry the same receipt safely.
6. Before changing accounts, remove the test setting or restore its prior value, and run `tokenmeter-claude revoke DIR SOURCE`. Revocation discards pending callbacks and prevents this binding from collecting again. Use a fresh directory for the new source. The collected local SQLite history remains in the original directory until the user removes it with all processes closed.

Claude Code documents how stdin, optional allowance windows, shell selection and command refresh work. Eligibility and execution depend on the installed version, account and managed policy. A callback timer can repeat the same cached data. [Claude Code status line](https://code.claude.com/docs/en/statusline) · [Settings](https://code.claude.com/docs/en/settings) · [Legal and compliance](https://code.claude.com/docs/en/legal-and-compliance)

## Interpret an observation

The parser accepts v2.1.80 and later 2.1.x versions. The callback schema has been reviewed through v2.1.333. `producer_version` names the version behind the last imported callback, and `producer_version_reviewed` is false when it is newer than that review. Treat those readings as provisional. The flag describes schema review alone, so an installed version still requires a real comparison at either value. Versions outside 2.1.x are rejected. The helper projects only the numeric version and the five-hour and seven-day windows from up to 64 KiB of input. Gateway spend and context-window fields are separate measurements and are discarded. The queue and CLI diagnostics contain no conversation content, transcript paths or credentials.

`used_scale4` is percentage multiplied by 10,000. A value of 235000 means 23.5%. A missing window has a null value. `received_at_ms` records local receipt time. `last_distinct_at_ms` records the latest change to that window. A repeated callback preserves the previous distinct timestamp. The callback supplies no provider measurement time or verified account identifier. Accordingly the CLI reports unknown attribution, a null provider timestamp and unverified freshness (`stale: true`). It cannot certify account-wide accuracy or alert eligibility. A closed Claude Code session produces no callbacks. Browser and mobile activity has no independently observed history here.

## Reconcile one selected log

With separate consent for a specific local file, run `tokenmeter-claude reconcile EXACT_VERSION ABSOLUTE_JSONL`. The command checks assistant entries against the exact selected producer version, consumes complete lines in bounded batches, reconciles message revisions, and prints counts and known totals. Unknown input or output remains null when no values are known. The CLI discards its in-memory store and random identifier key at process exit. Lines over 1 MiB are passed over unparsed and counted as oversized; an assistant record of that size is missing usage. Use the report's skipped, rejected, oversized, conflicted, unresolved-overlap and incomplete-line fields to interpret coverage. The caller of the reusable importer must identify stream rotation and increment its generation. The validation CLI processes one file per invocation.

## Acceptance evidence

Use consented ordinary activity. Record the installed version, OS and architecture, plan category, source window, official displayed value and reset, local observation times, observed difference and result. Keep evidence at this aggregate level. Keep raw input, account identifiers and screenshots containing private activity out of the repository. Review passive local use under the applicable provider terms before release.

| Cases | Evidence needed |
| --- | --- |
| F01–F02 | For each approved OS, record the real version/eligible plan and compare both automatic windows and resets against the official usage display during normal activity. Report display precision and observation lag. |
| F03–F05 | Observe idle, closed, offline, natural reset, absent-window and recovery behavior. Record whether idle or browser-only activity advances actual quota. |
| F06 | Validate an account switch and isolation. Record the independent evidence for any account attribution. The current callback alone supplies none. |
| F07–F09 | Run the synthetic mailbox, bounds, repeated-receipt, permission, privacy and package tests on all targets. Separately verify live shell invocation, managed policy and restoration of the user's prior status line on each target. |
| F10 | With the user's selected real file and exact version, compare the sanitized input, cache and output totals to a known ordinary session. Record discrepancies and coverage. |
| F11 | Have the owner review measured refresh and account coverage against RG-01 and resolve any provider permission question. |

## Comparison with the usage display

A [first check](https://github.com/b2mustang/TokenMeter/issues/6#issuecomment-8242075409) on 2026-12-30 found the 5-hour value 1 percentage point below `/usage`, for an unknown reason. On 2026-12-31, with the owner's consent, a second check on the same Windows x64 computer used Claude Code 2.1.358 and a Pro plan. Three sessions sent one short made-up prompt each. Every 10 seconds during that time, `claude -p "/usage"` printed the display of Claude Code. The owner's percentages are not recorded here.

| Session | 5-hour value, compared with `/usage` | 7-day value, compared with `/usage` |
| --- | --- | --- |
| 1 | 1 point lower | 1 point lower |
| 2 | equal | 1 point lower |
| 3 | equal | 1 point lower |

- The display showed the same two percentages in all ten readings, also before the first prompt. So the difference does not come from usage between two readings or from a delay in TokenMeter.
- All reset times matched to the minute.
- In both checks the collected value was equal or 1 point lower, and never higher. This fits a status line that rounds down and a display that rounds to the nearest whole number. Anthropic's documentation does not say how either is rounded, so this is an inference.
- TokenMeter stores the percentage that Claude Code supplies without rounding it. Every value received was a whole number.
- The stored data held no prompt text, user name or path, and the helper refused a callback after revocation.

The status line is the only documented source of these percentages. The documentation does not mention `/usage` with `-p`, so it served as a comparison here and is not used for collection.

**Owner decision, 2026-12-31:** a value that is equal to the display or up to 1 percentage point lower is accurate enough for a release. This settles the accuracy target proposed for F02. RG-01 stays open until the remaining checks are done.

Not covered: a natural reset, high usage, idle, closed and offline sessions, a change of account, Linux x64 and macOS arm64.

## Comparison with real logs

On 2026-12-31, with the owner's consent, TokenMeter read all Claude Code logs of one Windows x64 computer into a temporary database, which was then deleted. Only counts and totals were printed, and the owner's numbers are not recorded here.

A second count, written separately in Python, gave the same number of requests and the same input, cache read, cache write, output and total tokens. Claude Code writes several lines for one request. Counting every line would have given about three times the tokens. Every request had a final line, and no two final lines of a request disagreed.

Both counts use the message ID to recognize a request. Claude Code logs hold no running total that could confirm this independently, so a comparison with usage that Anthropic reports is still missing.

## Remaining evidence

The PR records the native CI and package results. Live Windows x64, Linux x64 and macOS ARM64 account comparisons and the RG-01 release decision require separate evidence. [TM-006 feasibility and acceptance plan](TM006_CLAUDE_QUOTA_FEASIBILITY.md) · [Issue #6](https://github.com/b2mustang/TokenMeter/issues/6)
