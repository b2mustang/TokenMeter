# Collection service and validation

`tokenmeter-service` is the headless part of the desktop application. It holds the user's choices, runs the collectors in the background and returns sanitized views. It does not depend on Tauri.

## Consent

- Every source is off at first: Claude Code history, Claude Code quota, Codex history, Codex limits, Ollama, LM Studio and power sensors. Each is turned on separately.
- Before the first opt-in, rate entry, task or shared folder, TokenMeter reads no tool folder and writes no file and no credential. Changing a setting also counts as a first use, because the choice has to be kept.
- Turning a source off withdraws consent in the database as well as in the profile. Recorded history stays until the user deletes it.
- Pause stops all recording. Gateways keep forwarding, so tools that use them keep working, and requests made during a pause are not recorded. Log files written during a pause are imported after it, because the tools themselves keep them.

## Storage

| Item | Place |
| --- | --- |
| Usage, energy, rates and tasks | `tokenmeter.sqlite` in the application data folder |
| Choices, subscription amounts, cloud energy assumptions, source identifiers, gateway ports, counts of skipped lines and which allowance windows have already alerted | `profile.json` in the same folder |
| Claude Code quota callbacks | a separate private folder for each opt-in |
| Codex limits | memory only |
| Identity key | Windows Credential Manager (this computer only), macOS Keychain or Linux Secret Service |

The identity key is the only secret. It keys the digests of provider identifiers, and gateway tokens are derived from it. It is never written to a file, a log or an export.

If the credential store is unavailable or the key is gone, nothing is collected, and stored history stays readable, exportable and deletable. The key is never replaced silently, because new records would then no longer match old ones and would be counted twice. A Linux desktop without a Secret Service cannot collect.

If the application data folder is reached through a symbolic link, the folder for quota callbacks is named by its real path. Its owner and permissions, and those of every parent folder, are then checked as before.

A lock file prevents two copies from collecting into one folder. A profile without its database, or a database without its profile, is reported and never overwritten.

## Collection

- Logs are found only under `projects` for Claude Code, and `sessions` and `archived_sessions` for Codex. Symbolic links are not followed. Only a digest of each file name is stored.
- A Codex session that moves to the archive folder is still the same file. A file that became shorter is read again, and records already imported are recognized.
- [Compressed Codex sessions](TM007_VALIDATION.md#compressed-sessions) are read like plain ones.
- Skipped lines, oversized lines, unreadable files and session files without per-response usage are counted and shown as gaps.
- Deleted history is not imported again from lines that were already read. The tools' own files are never changed.
- Exports contain the same aggregates as the window. An empty cell or `null` is unknown. An existing file is never replaced.

These cadences are provisional and wait for the owner's decision: logs and Claude Code quota every 30 seconds, power every 10 seconds, Codex limits every 5 minutes. [Codex limits](TM007_VALIDATION.md#account-limits) are described separately.

## Tasks

A task is a name with one or more periods ([FR-13](PRD.md#functional-requirements)). At most one period is open, which the database enforces, so no request counts for two tasks.

- Usage belongs to a task by the time at which its answer ended. Nothing in a usage record refers to a task. TokenMeter cannot tell which work caused a request, and the window says that everything on the computer counts.
- Requests without a recorded time belong to no task.
- Open power rows end when a task starts or stops, so energy does not leak into or out of a task.
- If the clock is set back, periods of one task are merged, so nothing counts twice in it. Two different tasks can then overlap.
- Names have up to 80 characters on one line. Upper and lower case of the letters A to Z make no difference. In a CSV export a name is quoted, and a name that a spreadsheet would run as a formula gets an apostrophe in front.
- A task stays open across a restart. Up to 1,000 tasks with 1,000 periods each are kept.

## Company reports

[Company reports](COMPANY_REPORTS.md) describes the file, the counting rules and the limits. In the service:

- The profile keeps the folder, the name, a random number for the report and the times in which reporting was on. Usage outside these times is never read for a report.
- The time is cut at each day in UTC and, if tasks are reported, at each start and stop of a task. Every piece belongs to one day and at most one task.
- A report is written by its own thread, never more than one at a time. A share that does not answer holds up neither the window nor the collection. After a failure the next try comes 15 minutes later, or with **Refresh**.
- The folder or server can change only while reporting is off, so that the last report still arrives. A new code for the same person on the same server continues the same report.
- A code for a server is tried before anything is stored. Its key goes to the credential store, and never to the profile, the window or an export. It is removed when the user disconnects.
- The temporary file gets a new random name and is created only if nothing has that name. A link that somebody else placed in the folder is therefore never followed.
- The page reads the folder when it opens, when the period changes and with **Read again**.

## Background, tray and alerts

- Closing the window ends TokenMeter, unless the user has chosen to keep collecting in the background.
- On Windows and macOS a tray icon shows the current allowances and sensor readings in its menu, and can open the window, pause and quit. An old reading is marked as out of date.
- Linux has no tray icon, because many desktops have no place for one and the system does not report that. Starting TokenMeter again shows the window of the copy that is already running. This works on every platform. To quit on Linux, turn the background setting off and close the window.
- Alerts are off until the user chooses a level. A window alerts once when it reaches that level and then stays silent until it resets, also after a restart. If the tool reports no reset time, the silence lasts for the length of the window. A reading that is out of date never alerts, and nothing alerts while collecting is paused.
- There is no preselected level. The rule of one alert per window is provisional and waits for the owner's decision.
- A notification contains the name of the tool and window, the percentage and the time until the reset. The system can still hide it. macOS does not report a failure, so the test button only says that the system was asked.

## Dependencies

`keyring-core` 1.1.1 with one native store per platform (`windows-native-keyring-store` 1.1.0, `apple-native-keyring-store` 1.0.3, `dbus-secret-service-keyring-store` 1.1.0). The `keyring` crate itself was not used because its newest version is a prerelease. All additions are MIT or Apache-2.0, except `subtle` (BSD-3-Clause, Linux). On 2026-12-30 GitHub listed no advisory that affects any of the 29 added package versions.

The desktop uses `notify-rust` 4.19.1 for notifications (`tauri-winrt-notification` 0.8.1 on Windows, `mac-notification-sys` 0.6.16 on macOS, the D-Bus library of the credential store on Linux) and the `tray-icon` feature of Tauri on Windows and macOS. All are MIT or Apache-2.0, and GitHub listed no advisory for them on the same day. Tauri's own notification plugin was not used, because it would also give the window commands that it does not need.

## Window

The overview shows tokens and requests for the last 7, 30 or 90 local days by day, or the last 12 calendar months by month, and by model, next to the allowances that Claude Code and Codex report and measured energy. Each of these stays separate. Tokens, requests, API prices and cloud electricity can be limited to one tool or model. Allowances, subscriptions, measured energy and exports are never filtered, and the window says so. Unreported counts appear as a dash with the number of requests affected. Each sensor has its own total and chart. Every chart can be read with the keyboard and as a table. The four source colors passed an automated check for contrast and color blindness on the window's background.

The cloud rate prices only the energy that the user assumes for cloud models. It never changes local results.

### Accessibility

On 2026-12-30 the window was checked with synthetic data in Chromium. The checker axe-core 4.14.1 reported nothing in any view, also at a width of 390 pixels, with both charts as tables and with the question before a deletion. It ran outside the project and is not a dependency. With real key presses, the focus order follows the page, the focus is never lost when a control disappears, and the question before a deletion starts on the answer that keeps the history. Field borders have a contrast of at least 3.6 to 1. With an emulated high contrast theme, the chosen view, the legend and the allowance bars stay visible.

An automated checker finds only a part of all problems. Nobody has used the window with a screen reader, and WebKit on Linux and macOS was not checked.

## Costs

The overview shows four figures next to each other and never adds them:

| Figure | Where it comes from |
| --- | --- |
| Subscriptions | Monthly amounts that the user types in, added up per currency. TokenMeter cannot see a bill. |
| The same tokens at API prices | An estimate for recorded Claude Code and Codex requests at published list prices, in US dollars. |
| Electricity on this computer | Measured energy at the user's local rate. |
| Electricity of cloud models | A range by the user's own assumption and cloud rate, marked as such. Unavailable without an assumption. See the [method](ENERGY_METHODOLOGY.md#cloud-energy-in-the-current-version). |

The list prices are part of the program (`crates/tokenmeter-core/src/pricing.rs`). They were read on 2026-12-30 from the official pages of [Anthropic](https://platform.claude.com/docs/en/about-claude/pricing) and [OpenAI](https://developers.openai.com/api/docs/pricing), and the window shows that date. TokenMeter does not download prices. All recorded requests use these prices, also those from before a price change.

- Each request is priced alone, because some models cost more above a certain request size: 100,000 input tokens for Claude Haiku 5.5 and 272,000 for several OpenAI models. Cached input counts towards the size.
- New input, cached input, cache writes and output have their own prices. Reasoning tokens are already part of the output.
- Codex does not record how long a cache write was kept, and older records do not mention writes at all. Such requests use the lowest price that fits, and the figure then says "at least".
- A request stays without a price if its model is not listed or one of its counts is missing. The window shows how many there are, and exports keep the cell empty. An unknown price is never shown as zero.
- A model name matches exactly, with or without a snapshot date. Names from other cloud platforms are not matched, because those platforms set their own prices.
- The estimate leaves out fast mode, service tiers, batches, regions, tool fees, discounts and taxes. The records that TokenMeter keeps do not show them, so real API use could cost more or less.
- Models on this computer have no API price.

## Evidence

Twenty-seven tests drive the whole service against synthetic logs, a synthetic runtime, a synthetic Codex and an in-memory credential store. They cover each statement above that concerns consent, pause, restart, archiving, compression, replacement, a locked or lost key, a second copy, deletion, prices, subscriptions, cloud energy, tasks, company reports and exports, and they check that prompt, reply, path, key and token markers are absent from every file written. Eighteen deliberate breakages were tried. One of them, which let a copy that does not collect answer the request to show the window, was missed at first; that check has been added.

Three more tests cover the periods of tasks, including a clock that is set back, and one opens a database of version 1 with the new version. Thirteen deliberate breakages of the task code were tried. One, which added a needless period when a task was stopped and continued in the same millisecond, was missed at first; that check has been added. No person has used tasks with real work yet.

The price calculation has its own tests, including Anthropic's published example and requests exactly at and just above each size limit. Ten deliberate breakages of it were all noticed. So were eleven in the cloud energy calculation. No estimate has been compared with a real API invoice.

A first import runs in batches in the background, and a call from the window goes before the next batch. Measured on one Windows computer on 2026-12-30 with synthetic logs, 800 files with 40,000 requests took 19 to 20 seconds, and no call waited longer than 0.2 seconds. Before this was corrected, the same import took 46 seconds and one call waited for 44 of them. Grouping 200,000 requests over 90 days for the overview took about 0.4 seconds.

CI also writes, replaces and deletes one synthetic entry in the real credential store on Windows and macOS, and in a GNOME keyring on Linux. On 2026-12-31, with the owner's consent, this service read the real log folders of one Windows computer. The totals matched a second count for [Claude Code](TM006_VALIDATION.md#comparison-with-real-logs) and [Codex](TM007_VALIDATION.md#comparison-with-real-sessions).

Two tests drive the commands through the real permission system. They show that each command is refused for another window and for a remote page, and that unknown sources and values are rejected. Forty-five tests cover the window with synthetic replies. On Windows, a development build was started with every source off: the first screen appeared, an unknown source was refused, no database was created and the window closed normally. That run used no real source.

A second Windows build with its own name, a key store in memory and a synthetic Codex was driven through the background functions on 2026-12-30. Windows accepted a test notification and one alert. The window was hidden after closing, and the hidden application used 0.1 to 0.3 seconds of processor time in 15 seconds, including the web view. A second start ended by itself within half a second and brought the first window to the front. With the setting off, closing ended the application. Whether a notification appears on screen, how the tray menu looks and everything on macOS and Linux still need a person to check them.
