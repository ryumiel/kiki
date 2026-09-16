# Release and Distribution Pipeline Roadmap

> **Status:** Planned
> **Affected areas:** `.github/workflows/`, `crates/kiki-desktop/`, `Cargo.toml` (root), CI infrastructure

## Goal

Kiki can be built, versioned, and distributed to users through an automated pipeline so releases are reproducible, auditable, and do not depend on a single developer's local machine.

## Why This Is A Roadmap Item

The project currently has no release automation, no changelog, no binary distribution CI, and no auto-update mechanism. Validation CI already covers dependency auditing, but shipping a binary to users today still requires manual builds on a local machine with no reproducibility guarantee. This spans multiple PRs across CI, Cargo configuration, Tauri updater config, version governance, and potentially a signing infrastructure.

## Current Status

- CI validates correctness (clippy, tests, contracts) and dependency auditing, but does not produce distributable artifacts.
- Tauri bundle configuration has `"targets": "all"` but no CI job invokes `cargo tauri build`.
- No `CHANGELOG.md` or automated changelog generation exists.
- Version numbers are declared independently in every crate manifest under `crates/`, in `crates/kiki-desktop/tauri.conf.json`, `desktop/package.json`, and `rio/package.json`, with no unification.
- `cargo audit` and `npm audit` already run in CI, but release-specific packaging and distribution steps are still absent.
- No code signing or notarization is configured.
- No Tauri updater plugin or update server URL is configured.

## Pilot-Visible Outcomes

- Users receive installable binaries (MSI/NSIS on Windows) built from a tagged release.
- Users can see what changed between versions via a changelog.
- Future: the app can check for and apply updates automatically.

## Technical Enablers

1. **Cargo release profiles** — `lto`, `codegen-units = 1`, `strip` for optimized release binaries. (See [tech debt: no-cargo-release-profiles](../tech-debt/no-cargo-release-profiles.md))
2. **Unified versioning** — single source of version truth, ideally `workspace.package.version` in root `Cargo.toml`, propagated to `tauri.conf.json` and `package.json`.
3. **Release CI workflow** — triggered on version tag push, runs `cargo tauri build`, uploads artifacts to GitHub Releases.
4. **Dependency auditing** — `cargo audit` and `npm audit` as CI gates (already present in validation CI; decide whether release CI should keep them advisory or blocking).
5. **Changelog automation** — generate from conventional commit history (e.g., `git-cliff` or `conventional-changelog`).
6. **Benchmarking baseline** — criterion benchmarks for audio resampler, DCS-BIOS parser, and binary codec to detect performance regressions before release. (Not blocking for first release, but needed for sustained quality.)

## Key Risks / Unknowns

- **Code signing:** Windows SmartScreen blocks unsigned binaries. Acquiring and maintaining a code signing certificate has cost and operational overhead.
- **Tauri updater:** Requires hosting an update manifest (JSON endpoint). GitHub Releases can serve this but needs configuration.
- **Native DLL bundling:** Vosk DLLs must be included in the installer. The current `build.rs` copies them to `target/` but the Tauri bundler may need explicit resource configuration.
- **LFS bandwidth:** Release CI builds may need large LFS files (speech model, test fixtures) which consume GitHub LFS bandwidth.

## Dependencies

- [Tech debt: no-cargo-release-profiles](../tech-debt/no-cargo-release-profiles.md) — must be resolved before release builds
- [docs/ci/pipeline-architecture.md](../ci/pipeline-architecture.md) — existing CI architecture
- [Roadmap: CI and Contract Confidence](ci-and-contract-confidence.md) — `cargo audit` and benchmark integration align with this item

## Exit Criteria

- A tagged push to `main` triggers a CI workflow that produces a signed (or at least reproducible) Windows installer
- The installer includes all required native DLLs (Vosk, etc.)
- A `CHANGELOG.md` is generated from conventional commit history
- Dependency auditing (`cargo audit` and `npm audit`) runs in CI (currently advisory)
- Version numbers are derived from a single source

## Non-Goals

- macOS or Linux distribution (Windows is the only DCS World platform)
- Public distribution channels (Microsoft Store, etc.) — GitHub Releases is sufficient initially
- Auto-update in the first iteration (installer-only is acceptable for v1)

## Closeout Rule

When the first automated release is successfully published to GitHub Releases, move durable CI configuration docs to `docs/ci/` and delete this file. The changelog and auditing processes become ongoing rather than roadmap-tracked.
