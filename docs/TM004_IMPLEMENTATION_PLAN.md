# TM-004 — Cross-platform application foundation: implementation plan and developer handoff

**Status:** Plan prepared, implementation and CI verification pending.  
**Issue:** [TM-004 / #4](https://github.com/b2mustang/TokenMeter/issues/4) | P0 | M1 Foundation  
**Dependencies:** TM-002 and TM-003 closed. TM-011 is a conditional gate for upstream source incorporation, not independent scaffolding.  
**Scope:** One foundational work package within the complete desktop MVP; not a separate product release.

## 1. Outcome and scope

Deliver an independently authored Tauri 2 desktop shell using Rust, React, TypeScript and Vite; a reusable Rust workspace core without Tauri dependencies; a minimal safe desktop screen with a typed read-only IPC command; deterministic local development commands; and a GitHub Actions matrix that compiles, tests and builds all approved native architectures. Provide private internal test installers as CI artifacts, not GitHub Releases. Keep application code unrelated to this issue out of scope: no provider authentication, log collectors, gateway, SQLite schema/migrations (TM-005), telemetry, energy algorithms, cloud sync, mobile, updater or release publication. Automatic authorized Claude quota is still a mandatory MVP gate (RG-01), not a TM-004 deliverable.

## 2. Proposed technical choices (implementation defaults)

| Item | Selection |
|---|---|
| Desktop | Tauri 2, official compatible CLI/API and Rust crates |
| Frontend | React, TypeScript strict mode, Vite SPA, npm |
| Node | Node 24 LTS, exact tested patch pinned in .node-version; confirm template and dependency engine ranges |
| Rust | Stable toolchain, exact compatible tested release pinned in rust-toolchain.toml; rustfmt + clippy |
| Workspace | Root Cargo.toml; src-tauri + crates/tokenmeter-core |
| Package version | 0.1.0-dev or valid development prerelease where supported; use 0.1.0 for bundlers requiring numeric versions and clearly label internal artifacts |
| Application identifier | com.b2mustang.tokenmeter (proposed independent identifier, confirm before public distribution) |
| Dependency locking | root package-lock.json and root Cargo.lock committed |
| UI tests | Vitest + React Testing Library; minimal render/status tests, ESLint |
| Rust tests | cargo test --workspace; core remains headless and platform-independent |
| CI | GitHub-hosted standard runners, explicit architecture checks; read-only permissions; no provider/signing secrets |

Exact versions and action commit SHAs must be resolved from trusted upstream during implementation, recorded and reviewed, not guessed in this plan. No project license decision is made here. Review ordinary dependency licenses and vulnerabilities; distinguish linking ordinary framework dependencies from importing upstream application source. If using generated upstream template source, verify its provenance/license and follow ADR-001/TM-011 as applicable before incorporating it. Prefer hand-authored minimal scaffold based on documented APIs to avoid importing template source before approval. Do not copy OpenQuota code/assets/configuration.

## 3. Repository layout

```text
TokenMeter/
  AGENTS.md
  CLAUDE.md
  README.md
  ROADMAP.md
  docs/
    TM004_IMPLEMENTATION_PLAN.md
    DEVELOPMENT.md                     # new developer setup and limitations
  .github/workflows/ci.yml
  .gitignore
  .node-version
  rust-toolchain.toml
  Cargo.toml                          # workspace + resolver
  Cargo.lock
  package.json
  package-lock.json
  index.html
  vite.config.ts
  tsconfig.json                       # strict, plus other configs if needed
  eslint.config.js
  src/
    main.tsx
    App.tsx
    App.test.tsx
    styles.css
    lib/desktop.ts                    # typed IPC adapter, isolated
  src-tauri/
    Cargo.toml
    build.rs
    tauri.conf.json
    capabilities/default.json
    icons/                            # independently authored or approved assets
    src/main.rs
    src/lib.rs                        # composition root, narrow commands
  crates/tokenmeter-core/
    Cargo.toml
    src/lib.rs
    tests/foundation.rs               # optional if unit tests sufficient
```

Do not replace existing planning files or recreate the Git repository. Create further provider/storage/telemetry crates only when relevant issues define their contracts. TM-005 may proceed in parallel against the core boundary; coordinate workspace manifest changes and avoid schema work in TM-004.

## 4. Native build matrix and prerequisites

| Platform | Proposed runner | Expected runner architecture | Rust target | Internal bundle |
|---|---|---|---|---|
| Windows x64 | windows-2025 | X64 | x86_64-pc-windows-msvc | NSIS .exe |
| Linux x64 | ubuntu-22.04 | X64 | x86_64-unknown-linux-gnu | .deb |
| macOS Apple Silicon | macos-15 | ARM64 | aarch64-apple-darwin | .app / .dmg |

GitHub's current private runner reference lists these labels and architectures; check availability at execution and fail on mismatch. Prefer Ubuntu 22.04 for older glibc baseline, subject to runner support; Ubuntu 24.04 is a documented fallback, not proof of 22.04 compatibility. No Intel Mac or other ARM targets. Runner image OS is not a declaration of minimum supported OS.

Windows: Visual Studio Build Tools with Desktop development with C++ / MSVC x64 toolset and Windows SDK, Edge WebView2 Runtime, native x64 Node and Rust MSVC toolchain. Check WiX only if MSI is added later. NSIS packaging may download bundler tools; verify trusted sources and avoid signing secrets in CI.

Linux (Ubuntu/Debian baseline, verify package availability on selected runner):
```bash
sudo apt-get update
sudo apt-get install -y libwebkit2gtk-4.1-dev build-essential curl wget file \
  libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
```
Add pkg-config if absent; confirm GTK3/WebKitGTK and tray build dependencies. Add Xvfb only if a Linux GUI smoke test is explicitly used. .deb is the initial artifact; AppImage, RPM and other distributions require later validation. Document Linux environments without a tray; the window remains usable.

macOS: Apple Silicon native Node/Rust, Xcode or Xcode Command Line Tools (xcode-select --install for local setup), verify xcodebuild -version, SDK and architecture. Build arm64 natively; no Rosetta substitution. Internal unsigned/ad-hoc artifacts may require local developer handling; no disabling OS security globally. Developer ID signing and notarization deferred to M6. Record tested macOS versions and deployment target rather than assuming broad compatibility.

All: Git, Node/npm, rustup, rustfmt/clippy, editor. Check disk/time limits on private CI; macOS consumes account compute allowance and may be charged. No paid runners without owner approval.

## 5. Implementation steps

### A. Branch and setup

```bash
git clone https://github.com/b2mustang/TokenMeter.git
cd TokenMeter
git switch -c feature/tm-004-foundation
```

Use existing AGENTS.md/CLAUDE.md. Record initial git status. Confirm toolchain versions and compatibility; pin them. Do not run a generator over the existing checkout. Independently create the Vite/React and Tauri shell; official Tauri create-project and frontend docs serve as references. If proposing generator-derived files, stop at the relevant source reuse review rather than treating the template as automatically cleared.

### B. Workspace and application shell

Create root Cargo workspace with members src-tauri and crates/tokenmeter-core and resolver compatible with chosen edition; use an explicit Rust edition and consistent crate version. The core exposes a tiny pure foundation-status function with unit tests and no Tauri dependency. Desktop crate depends on core by relative path. Use Tauri build.rs and entry point, register only a typed read-only get_app_status command returning app name, version, build target and a clearly labeled not-configured status. Serialize with serde; avoid reading environment secrets or account information. No storage initialization until TM-005.

Create React/Vite SPA with accessible status screen (TokenMeter, build version, platform, provider status "Not configured", no fabricated usage). Call command through @tauri-apps/api/core invoke with typed result; display explicit unavailable/error if not running within Tauri. Mock invocation only in labeled test fixtures. No invented data or API endpoint. Use keyboard-accessible controls and semantic status; a basic theme is enough.

Configure Tauri frontendDist ../dist relative to src-tauri, beforeDevCommand npm run dev, devUrl http://localhost:1420, beforeBuildCommand npm run build; Vite bind loopback and strict port. Set independent identifier and bundle metadata, use minimal original icons in supported formats. Configure restrictive production CSP allowing only necessary local assets and Tauri IPC (platform-specific IPC origin where needed); avoid remote origins, wildcard network access, shell/process/fs/http plugins or broad permissions. Keep capability scoped to the main window; register only required commands and explicitly restrict app commands using the Tauri permission mechanism where applicable. No remote WebView navigation, updater or credential access. Inspect generated permissions/configuration and verify actual packaged IPC works. Dev HMR policy must not leak into production.

### C. Scripts and tests

Establish npm scripts: dev, build (typecheck + Vite build), typecheck, lint, test (non-watch), tauri. npm ci on a fresh clone. Use local CLI from lockfile, not floating npx downloads.

```bash
npm ci
npm run typecheck
npm run lint
npm test
npm run build
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
npm run tauri -- dev
```

Build frontend before compiling Rust desktop crate if Tauri context generation requires dist. Verify core tests independently (cargo test -p tokenmeter-core --locked); use synthetic fixtures only. Frontend tests check initial status, successful typed IPC response and rejection/error. Rust tests validate pure status and serialization contract. Use production build to check CSP/IPC. Add ignore rules for node_modules, dist, target, .env*, secrets, local DB/logs and OS files; keep both lockfiles and any safe .env.example. No personal data in tests or CI logs.

### D. CI workflow design (implement in feature branch)

Trigger push to main, pull_request to main and workflow_dispatch; avoid pull_request_target. Set top-level permissions contents: read, checkout persist-credentials false, bounded timeouts, concurrency cancel superseded runs, fail-fast false for matrix. Pin every action by verified full commit SHA; do not invent SHAs. Setup Node using .node-version; setup exact Rust from rust-toolchain.toml and rustup target add matrix target; cache npm and Cargo safely by OS/arch/toolchain/lockfiles, not credentials. Avoid publishing packages/releases. Check account Actions quota before repeated builds.

Matrix include records:
- windows-2025 / X64 / x86_64-pc-windows-msvc / nsis
- ubuntu-22.04 / X64 / x86_64-unknown-linux-gnu / deb
- macos-15 / ARM64 / aarch64-apple-darwin / dmg

Per job:
1. Assert runner.arch equals expected; record runner OS, image/version, native Node architecture, rustc -vV host, rustup target list --installed; fail on mismatch (not merely label artifact arm64).
2. Install platform prerequisites; check node/npm, Rust, system compiler/WebKit or Xcode as applicable.
3. npm ci; npm run typecheck; npm run lint; npm test; npm run build.
4. cargo fmt --all -- --check; cargo clippy --workspace --all-targets --locked --target MATRIX_TARGET -- -D warnings; cargo test --workspace --locked --target MATRIX_TARGET. Native tests must actually execute.
5. npm run tauri -- build --target MATRIX_TARGET --bundles MATRIX_BUNDLE. Confirm exact CLI options against pinned Tauri version.
6. Verify expected package exists and inspect architecture (Windows PE machine type, Linux ELF/DEB arch, macOS Mach-O via file/lipo); record checksums and file sizes; do not rely on file extension.
7. Upload only expected bundles/checksum/build evidence as private workflow artifacts, named tokenmeter-internal-OS-ARCH-COMMIT; proposed retention 7 days. Set if-no-files-found error. Use target/<triple>/release/bundle/... for workspace target output, confirm actual cargo target directory. No public releases, tags, publishing tokens, provider secrets or updater keys.
8. Confirm lockfiles unchanged after build, or fail and update intentionally in PR. Ensure no workflow uses secrets beyond minimal default repository token.

Use GitHub Actions runner context expressions safely; do not interpolate untrusted event content into shell. Review actions, Rust/npm dependencies and license notices; no silent skips or allow-failure on required matrix jobs. CI job success establishes compile/test/package, not native GUI smoke or final release readiness. For private repository Actions settings or branch protection, ask owner if unavailable; do not change permissions automatically.

### E. Manual native smoke and handoff

Download internal artifacts on each approved architecture. Verify checksum, install/launch, window title/version, status IPC, error state, normal close/relaunch, keyboard navigation, no provider/network/credential access by default, uninstall where applicable. Linux: test default usable window without tray; if no tray exists in scaffold, document design and defer actual tray behavior to M5. Record OS build, arch, webview/runtime, artifact SHA, screenshots without private content, pass/fail and exact limitations. Do not claim runtime testing if device unavailable. TM-004 requires native CI evidence; full T13 installer/runtime matrix is mandatory before MVP release. Initial internal smoke gaps should remain tracked and explicitly communicated.

## 6. Work breakdown and acceptance

| Task | Output | Dependency | Estimate (focused engineering hours) |
|---|---|---|---:|
| A | Toolchain/branch and dependency review | TM-002/003 | 1–2 |
| B | Independent React/Tauri/Rust scaffold | A | 2–4 |
| C | Typed IPC and basic tests | B | 2–3 |
| D | Native matrix and internal packaging | B,C | 3–6 |
| E | Dev guide, evidence and review | D | 1–3 |
| Total | Foundation only | | 9–18 |

Estimates exclude CI queue delays, owner access, signing and difficult environment fixes; no completion date promised. PR checklist:
- [ ] Existing project docs preserved, no unrelated implementation or third-party source imported without gate.
- [ ] Pinned compatible toolchains, reviewed dependencies, committed lockfiles and reproducible local commands.
- [ ] Pure core has no dependency on Tauri; minimal read-only typed IPC, UI status and tests pass.
- [ ] All three native matrix jobs pass compile, format/lint, tests and internal package creation; architecture checks and artifact hashes recorded.
- [ ] DEVELOPMENT.md explains prerequisites, commands, runner/OS matrix, Linux tray fallback plan, install limitations, troubleshooting and unsigned internal artifact restrictions.
- [ ] Native GUI smoke evidence recorded where available; any missing runtime evidence explicitly tracked (T13 remains release gate).
- [ ] Private repo, no public releases, credentials, account integration, updater, cloud services or unapproved upstream code.
- [ ] PR links #4, documents CI run URL and known limitations. Close TM-004 only after original issue acceptance criteria and above foundation gates are verified; do not close based on the planning document.

## 7. Developer execution prompt

Implement GitHub issue TM-004 (#4) in b2mustang/TokenMeter, on feature/tm-004-foundation. Read AGENTS.md, CLAUDE.md, docs/PRD.md, docs/ARCHITECTURE.md, docs/TEST_PLAN.md, ADR-001 and this plan first. Confirm clean checkout; create independent minimal Tauri 2 + Rust workspace + React/TypeScript/Vite scaffold, typed read-only status IPC and tests; pin exact compatible toolchains, lock dependencies, and configure native Windows x64, Ubuntu x64 and macOS arm64 GitHub Actions with private internal bundles only. Do not import OpenQuota or unapproved generated source, implement provider/auth/storage/telemetry features, publish releases or change repository visibility. Run local checks available on the development OS; push a feature branch and open a PR for review, then capture actual native CI run evidence. If any test, access, platform, packaging or security gate is blocked, record it honestly and leave the issue open. Coordinate with TM-005; no overlapping schema work. Report changed files, exact commands/results, run URLs, artifact checksums, residual risks and requested owner decisions.

## 8. References and limitations

Checked official documentation 2026-11-28:
- [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/), [create project](https://v2.tauri.app/start/create-project/), [frontend configuration](https://v2.tauri.app/start/frontend/), [CLI](https://v2.tauri.app/reference/cli/).
- [Tauri CI distribution](https://v2.tauri.app/distribute/pipelines/github/), [Debian bundling](https://v2.tauri.app/distribute/debian/), [Windows installer](https://v2.tauri.app/distribute/windows-installer/), [distribution](https://v2.tauri.app/distribute/).
- [Tauri capabilities](https://v2.tauri.app/security/capabilities/), [CSP](https://v2.tauri.app/security/csp/).
- [GitHub runner reference](https://docs.github.com/en/actions/reference/runners/github-hosted-runners), [workflow syntax](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax), [secure use](https://docs.github.com/en/actions/reference/security/secure-use).
- [Node release schedule](https://nodejs.org/en/about/previous-releases).

Runner availability, exact versions, dependency/notice review, costs, build compatibility, minimum OS versions and runtime results must be validated during implementation. This document is a plan; no source files, CI workflows, builds, installs, account settings or test execution have been performed by this planning task.
