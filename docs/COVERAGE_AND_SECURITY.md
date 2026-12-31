# Coverage, security and license review

Status on 2026-12-30 for the current state of `main`. This is a working review by the developer of the code, not an independent audit and not a release approval. [Test plan](TEST_PLAN.md) · [Requirements](PRD.md)

## What works where

- **Live**: used with the real tool, account or hardware on this platform.
- **Tests**: automated tests with synthetic data pass on this platform in CI. No real tool was involved.
- **CI**: the real program or package ran on a CI machine, and no person looked at it.
- **Build only**: it compiles there and nobody has used it.
- **No**: not available.

| Function | Windows x64 | Linux x64 | macOS arm64 | Still open |
| --- | --- | --- | --- | --- |
| Claude Code tokens | Live, equal to a [second count](TM006_VALIDATION.md#comparison-with-real-logs) of real logs | Tests | Tests | Comparison with usage that Anthropic reports; real logs on Linux and macOS |
| Claude Code allowance | Live twice, [equal to `/usage` or 1 point lower](TM006_VALIDATION.md#comparison-with-the-usage-display) | Tests | Tests | All other cases in [TM-006](TM006_VALIDATION.md#acceptance-evidence); mandatory for a release |
| Codex tokens | Live, [explained against the running totals of Codex](TM007_VALIDATION.md#comparison-with-real-sessions) | Tests | Tests | Real logs on Linux and macOS |
| Codex limits | Live, [one reading that matched the display of Codex](TM007_VALIDATION.md#account-limits) | Tests | Tests | A live reset, more than one limit, a change of account; Linux and macOS |
| Ollama | Live, [one request](TM008_TM009_VALIDATION.md#evidence) | Tests | Tests | Other endpoints; a real Ollama on Linux and macOS |
| LM Studio | Tests | Tests | Tests | A real LM Studio on each platform |
| NVIDIA graphics card power | Live, idle only | Tests | No | Under load, and against a wall meter |
| AMD graphics power | No | Tests | No | Real hardware |
| Processor power | No | Tests | No | Real hardware; many systems let only root read it |
| Rates, costs, exports, deletion | Tests | Tests | Tests | A comparison with a real API invoice |
| Tasks | Tests | Tests | Tests | Use by a person with real work |
| Company reports | Tests; folder dialog live | Tests; folder dialog built only | Tests; folder dialog built only | A real network share or server with several people |
| Credential store | Live, one synthetic entry | CI, one synthetic entry in a GNOME keyring | CI, one synthetic entry | A locked store, and other Secret Services on Linux such as KWallet |
| Tray menu | Created; look not checked | No, [by design](SERVICE_VALIDATION.md#background-tray-and-alerts) | Build only | A person has to look at it |
| Notifications | Accepted by Windows; not seen | Build only | Build only | A person has to look at them |
| Window | Live, with every source off and with synthetic sources | CI, opened and closed with every source off | CI, opened with every source off | Use by a person, also with a screen reader. [Keyboard and contrast](SERVICE_VALIDATION.md#accessibility) were checked with synthetic data |
| Installer | CI | CI, also on clean Ubuntu 22.04 and 24.04 images | CI | Installation by a person, an update from an older version, and signed packages |

CI uses Windows Server 2025, Ubuntu 22.04 and macOS 15. Other versions have not been tried. The macOS package asks for macOS 11 or newer. The Windows installer does not install the WebView2 runtime. Windows 11 includes it, and on an older Windows it may be missing.

What the sources cannot see is listed with each of them: [Claude Code](TM006_VALIDATION.md), [Codex](TM007_VALIDATION.md#coverage-and-gaps), [Ollama and LM Studio](TM008_TM009_VALIDATION.md#coverage-and-gaps), [power](TM010_VALIDATION.md#sensors).

## Security

| Boundary | How it is kept | Evidence |
| --- | --- | --- |
| Consent | Every source is off at first. Nothing is read or written before the first choice. | Service tests |
| Stored content | Readers take only named numeric fields, model names, times and identifiers. Identifiers are stored as keyed digests. | Tests search every written file for prompt, reply, path, key and token markers |
| Internet | TokenMeter itself opens no connection to the internet and has no updater or telemetry. It connects to a report server only after the user entered its code. If Codex limits are on, the user's own Codex contacts OpenAI. | Review of every connection and started program in the source |
| Local network | The desktop's gateways listen on 127.0.0.1 only, need a random token and reach one loopback runtime. | Gateway tests, including foreign hosts, absolute addresses and `CONNECT` |
| Shared folder | Off by default. Only counts under an entered name are written, and only from the time in which reporting is on. Files in the folder are read as untrusted: limited, strictly checked and never followed as links. | Tests with damaged, forged, copied, oversized and linked files; a search of the report for prompt, path and identifier markers |
| Report server | A program of its own that nobody has to use. TLS 1.3 only, one accepted certificate, a personal key for each person, and names that the server assigns. See [Report server](REPORT_SERVER.md#how-it-is-protected). | Tests over TLS with other certificates, keys, names and rights, and without TLS |
| Shared model server | An optional part of the report server's program. It needs a certificate or the explicit choice `--unprotected`, and a personal key for each person. It passes on only the use of models, to one port on the same computer. See [Shared model server](MODEL_SERVER.md#how-it-is-protected). | Tests over TLS with a synthetic model server, other keys and refused commands; a search of every written file for prompt, reply and key markers |
| Other programs | Only `codex`, `nvidia-smi` and the system's own command to stop a process that TokenMeter started. All are started by absolute path without a shell. | Source review, tests with a synthetic Codex |
| Provider accounts | No password, token or browser session of a provider is read. Codex is asked for limits and nothing else. | Tests check the exact requests |
| Own secrets | One key in the credential store of the system. Without it nothing is collected. A personal key for a report server is kept in the same way. | Service tests; the real store of each system in CI |
| Window | Twenty-seven commands for one local window. It cannot name a file or a folder: the user chooses the shared folder in a dialog of the system. The only network address it can pass on is the one in a complete code for a report server. Only bundled scripts run. | Permission tests with another window and a remote page |
| Files of other users | On Linux and macOS the data folder has mode 0700. On Windows it has the permissions of the user's own application data. The folder for quota callbacks is checked for owner and access rights on every platform. | Mailbox tests; the data folder by source review |
| Hostile input | Lines, messages, replies, unpacked archives and counts of files are limited in size. A malformed line is skipped and counted. | Tests of limits and malformed input |
| Memory safety | `unsafe` code exists only in the two files that ask the system for the owner and access rights of a folder. | Source review |

Known limits: another program that runs as the same user can read the database and the gateway token. The database is not encrypted.

### Dependencies

`python .github/scripts/check_advisories.py` compares `Cargo.lock` with the public [OSV](https://osv.dev) database. On 2026-12-31:

- `serde_json` 1.0.154 had three advisories. The desktop now uses 1.0.157, which corrects them. The published stack overflow (RUSTSEC-2026-0650) was tried with Claude Code and Codex log lines on the old version. It had no effect, because these readers never build the general structure in which it happens.
- `chrono` is listed as unmaintained. It is in the lockfile for a platform or feature that the desktop does not use.
- No advisory was found for the other 494 crates.

`npm audit` found nothing in the four packages of the window. It lists two moderate findings in `minimatch` and one of its parts, which only the style checker uses during development. Every corrected release was less than a week old, so the update waits.

## Licenses

- The desktop links 342 other crates on at least one platform. Nearly all offer MIT or Apache-2.0. The exceptions are Unicode-3.0 (18 crates of ICU data and code), BSD-3-Clause (`alloc-no-stdlib`, `alloc-stdlib`, `subtle`, and parts of `brotli` and `aws-lc-sys`), ISC (`rustls-webpki`, `untrusted`, and parts of `aws-lc-rs` and `aws-lc-sys`), Zlib (`foldhash`) and MPL-2.0 (`cssparser`, `cssparser-macros`, `dtoa-short`, `option-ext`, `selectors`). They are used unchanged.
- React, React DOM, Scheduler and the Tauri API for the window are MIT, or MIT or Apache-2.0.
- The encryption for the report server comes from `rustls` with AWS-LC, which is C code that is compiled into the desktop.
- `tokenmeter-server` links a few more crates, such as `rcgen` and, on Linux and macOS, `signal-hook-registry`. Its packages contain their own [notices](../packaging/server/THIRD-PARTY-NOTICES.txt), and CI checks them in the same way.
- All notices are in `THIRD-PARTY-NOTICES.txt`, which every package contains. CI fails if a linked crate has none.
- No source of another application was copied, so the reuse gate ([TM-011](https://github.com/b2mustang/TokenMeter/issues/11)) has not been used.
- TokenMeter itself has no license yet. Until the owner decides, nobody else has permission to use or change it, although the repository is visible.

## Waiting for the owner

- The mandatory check of the Claude Code allowance on all three platforms (RG-01)
- Signing for Windows, and signing and notarization for macOS
- License of TokenMeter, and whether the repository stays public
- Defaults for retention, polling and repeated alerts
- An independent review, if wanted, and the release itself
