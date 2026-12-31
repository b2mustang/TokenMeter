# Developing TokenMeter

The TM-004 desktop window reads application identity, development version, native Rust target and provider configuration status from a single Tauri command, `get_app_status`. Its data comes from `crates/tokenmeter-core`. The core can be built and tested independently of Tauri, a display server and a WebView. The foundation starts with all providers unconfigured.

## Set up a native development machine

Install Git, the native Node.js version in `.node-version` (with npm), and rustup for your host. Run commands from the repository root. Rustup reads `rust-toolchain.toml` there and installs the pinned compiler, rustfmt and Clippy. Dependency resolution is recorded in `Cargo.lock` and `package-lock.json`. Keep local credentials, session logs and signing material outside the checkout.

| Target | Native build prerequisites | Internal package |
| --- | --- | --- |
| Windows x64 | Install Visual Studio Build Tools with **Desktop development with C++**, MSVC x64 and a Windows SDK. Use the MSVC Rust host and install the Edge WebView2 Evergreen Runtime. The first bundle build needs access to the NSIS tools used by the Tauri bundler. | NSIS `.exe` |
| Ubuntu 22.04 x64 | Install the packages below. Development needs GTK 3, WebKitGTK 4.1 and a desktop session for the window. Install the DEB through apt so the system resolves its runtime dependencies. | Debian `.deb` |
| macOS Apple Silicon | Install Xcode Command Line Tools (`xcode-select --install`) or Xcode with its macOS SDK. Use native arm64 Node and Rust. Check `uname -m` and `xcrun --show-sdk-version`. | `.dmg` containing a native `.app` |

```sh
sudo apt-get update
sudo apt-get install -y build-essential pkg-config curl wget file libwebkit2gtk-4.1-dev \
  libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
```

TokenMeter shows no tray icon on Linux, so it works the same on desktops without an indicator host. [Background, tray and alerts](SERVICE_VALIDATION.md#background-tray-and-alerts) describes how to keep it running and how to see its window again. The CI runner image identifies a build environment. Minimum supported end-user OS and runtime versions require installation testing. The macOS bundle declares an 11.0 deployment target.

See the framework's [native prerequisites](https://v2.tauri.app/start/prerequisites/) and platform guides for [NSIS](https://v2.tauri.app/distribute/windows-installer/), [DEB](https://v2.tauri.app/distribute/debian/) and [DMG](https://v2.tauri.app/distribute/dmg/).

## Run the app

```sh
npm ci
npm run tauri -- dev
```

Vite listens on `127.0.0.1:1420` for the native development window. If startup reports a port conflict, stop the conflicting local dev server and retry with the configured port. If PowerShell blocks its npm script shim, invoke `npm.cmd` with the same arguments. Running `npm run dev` in a standalone browser shows the desktop connection as unavailable. In the native window the build target comes from Cargo at compile time. Provider status should read **Not configured**.

## Run the checks

```sh
npm ci
npm run typecheck
npm run lint
npm test
npm run build
cargo fmt --all -- --check
cargo test --locked -p tokenmeter-core
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

The frontend build creates `dist/`, which the production Tauri context embeds. If context generation reports a missing frontend distribution, run `npm run build` first. The headless core test command works without a frontend build. Use synthetic fixtures for any new tests.

## Build and check a package

Run the command for the current native host.

```sh
# Windows x64
npm run tauri -- build --target x86_64-pc-windows-msvc --bundles nsis
# Linux x64
npm run tauri -- build --target x86_64-unknown-linux-gnu --bundles deb
# macOS arm64
npm run tauri -- build --target aarch64-apple-darwin --bundles dmg
```

By default Cargo places bundles under `target/<rust-target>/release/bundle/`. The development version identifies the application in the status window. The packager uses numeric version `0.1.0` for platform compatibility. Treat these artifacts as internal development builds. Public distribution, signing and macOS notarization require owner review.

CI runs frontend and Rust checks before packaging on `windows-2025`, `ubuntu-22.04` and `macos-15`. The jobs check native architecture, inspect each package and record the bundle size and SHA-256. Then `.github/scripts/smoke_install.py` installs the package on the CI machine, opens and closes the window, updates and removes it. On macOS it ends the program with a signal instead of the close button. It keeps two pictures of the window with the evidence, and it refuses to run anywhere else. Download the matching artifact from the private workflow run. Compare the checksum against the **extracted installer file** using `Get-FileHash -Algorithm SHA256` on Windows, `sha256sum` on Linux or `shasum -a 256` on macOS. The Actions archive digest covers the outer download.

For an installation smoke test, record the run, package hash, OS build, native architecture and WebView version. Install the package in a test account, launch it, read the version and target, turn a source on and off, use the window with the keyboard, close it, relaunch and uninstall. Check the Linux window in a session without a tray. Follow local OS policy for internal unsigned packages. If policy blocks installation, record that result and leave OS security settings enabled. Report native package evidence and manual runtime results separately in the PR. See [T13 and the other release gates](TEST_PLAN.md).

### Package of the server

`tokenmeter-server` has packages for Windows x64 and Ubuntu x64. Build it natively:

```sh
# Windows x64, after the package of the desktop, which downloads NSIS
cargo build --release --locked --target x86_64-pc-windows-msvc -p tokenmeter-server
python packaging/server/build.py x86_64-pc-windows-msvc
# Linux x64
cargo build --release --locked --target x86_64-unknown-linux-gnu -p tokenmeter-server
python3 packaging/server/build.py x86_64-unknown-linux-gnu
```

The package is in `target/<rust-target>/release/bundle/server/`. `packaging/server/` has the installer script, the systemd unit, the scripts of the Debian package and the notices. CI builds both and runs `.github/scripts/smoke_server.py`, which installs a service and therefore refuses to run anywhere else.

## Source and permission boundaries

The local main window can call twenty-seven commands, listed in `src-tauri/build.rs` and `src-tauri/capabilities/default.json`. They return the build information and sanitized views, and change the user's own choices: sources, pause, rates, tasks, subscription amounts, cloud energy assumptions, company reports, exports, deletion, background use and alerts. One command shows a fixed test notification. No command accepts a file path, a network address or free text, apart from prices, currency codes and the connection code of a report server, which are parsed strictly, and short labels: the name of a task or a subscription, the name in company reports, and the model and source of an energy assumption. Their length and characters are limited. Errors are fixed codes. The production page uses bundled assets, a restrictive CSP and a capability scoped to that window. Development uses a separate CSP for the loopback server. The window checks the form of every reply and shows an error for anything else.

The window calls `tokenmeter-service`, which owns collection. See [Collection service and validation](SERVICE_VALIDATION.md).

### API list prices

`crates/tokenmeter-core/src/pricing.rs` holds the prices for the API estimate. To update them, read both pages named at the top of that file, change the table and set `PRICES_CHECKED_ON` to that day, in one commit. Check every row, because the helper functions derive cache writes and large requests from fixed ratios that a new model may not follow. Do not add a model without a published price. See [Costs](SERVICE_VALIDATION.md#costs).

### Headless storage

`tokenmeter_core::storage::Store` opens an explicitly supplied local SQLite path or an in-memory database. The schema uses STRICT tables and foreign keys. Each file in `migrations` is one version, and a missing version is added when a database is opened. Never change a migration after it was pushed; add a new one. An older TokenMeter refuses a newer database. File-backed stores use WAL and FULL synchronous writes. On reopen, the store checks the migration checksum. A future schema, a different migration checksum or an unrelated database requires caller intervention.

Register a consented source before recording usage or quota. The caller owns the storage connection and the private 32-byte key used to derive scoped identities. A cursor conflict requires reading the committed checkpoint and collecting the batch again. For history deletion, pause the collector, revoke its collection consent and delete the scoped event range. Granting consent again preserves the committed high-water mark.

The tests exercise synthetic provider mappings and energy arithmetic. Production adapters must validate their source versions, account binding and freshness. Project aliases are opt-in. The product defaults for refresh and retention, and historical rate corrections, still require decisions. The desktop creates no database until the user turns on a source or enters a rate.

The packager includes `THIRD-PARTY-NOTICES.txt` and the Rust toolchain's compressed `COPYRIGHT-library.html` (`RUST-STD-NOTICES.html.gz`). When changing a lockfile, review the native dependency graph for all three targets, the frontend runtime packages and any installer components. `python .github/scripts/check_notices.py TARGET...` fails if a crate that the desktop or the server links has no entry, and CI runs it for each target. The initial inventory used cargo-about 0.9.3 with the production `custom-protocol` feature and development dependencies excluded. Retain exact license and notice text from the locked archives or their recorded upstream revisions. Refresh the standard-library notice from the pinned Rust toolchain when updating Rust. Run `npm audit` and `python .github/scripts/check_advisories.py` against the updated locks and record the result in [Coverage, security and license review](COVERAGE_AND_SECURITY.md#dependencies). The script sends the public names and versions of the crates to the OSV database and fails if a linked crate has a published vulnerability. It is not part of CI, because a new advisory would then stop unrelated changes.

TokenMeter's own license decision remains with the owner. Consult [ADR-001](ADR-001-SELECTIVE-REUSE.md) and [TM-011](https://github.com/b2mustang/TokenMeter/issues/11) before proposing any upstream application source or assets.
