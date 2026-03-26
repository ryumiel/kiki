# CI Pipeline Architecture

## Overview

The CI pipeline validates every push to `main` and every pull request. It runs
Rust static analysis, tests, and binary builds on Windows (the target platform),
TypeScript tests and contract validation on Linux, and a cross-language IPC smoke
test inside the Windows Rust job that exercises the full Core ↔ Agent handshake.

**Workflow file:** [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml)

---

## Job Topology

```
           rust (clippy+test+build+ipc-smoke)   typescript-tests  contract-validation  desktop-ipc-boundary
              [windows, 50 min]                 [ubuntu, 10 min]   [ubuntu, 10 min]     [ubuntu, 5 min]
```

- `rust` runs all Windows-dependent work in a single job to minimize billable
  minutes, avoid a second LFS restore, and keep the smoke test on the same VM
  as the built CLI.
- `typescript-tests`, `contract-validation`, and `desktop-ipc-boundary` run on
  Ubuntu with no LFS dependency.

---

## Design Decisions and Rationale

### Why one consolidated Rust job instead of three parallel jobs

Windows runners bill at a **2x multiplier** on GitHub Actions. The previous
multi-job Windows layout paid repeated overhead for checkout, LFS restore, mtime
restore, toolchain install, and cache download. Consolidating those steps into a
single Windows job reduces duplicated setup and avoids a second VM just to run
the IPC smoke test.

`cargo clippy` uses its own `CARGO_TARGET_DIR` (`target/clippy`) because clippy
artifacts do not meaningfully reuse normal build outputs. `cargo test` and the
later CLI build share `target/dev` so the build step can reuse the test step's
compiled dependencies instead of rebuilding them in a second tree. These are set
as step-level `env:` variables rather than job-level.

If clippy fails, the job stops before test and build — no wasted compute.

### Why `git-restore-mtime` is required

Cargo uses **mtime-based fingerprinting** to decide whether to recompile.
`actions/checkout` sets all file timestamps to "now", making every source file
appear newer than cached artifacts. Without mtime restoration, cargo recompiles
the entire workspace despite a cache hit.

`chetan/git-restore-mtime-action` (SHA-pinned to `d186aca54f8760da4dec55313195e51ed3ebb0b3`)
restores file modification times from git commit history. This requires
`fetch-depth: 0` on checkout.

### Why cargo deps are bundled into the target cache

Earlier CI versions used a separate `cargo-deps-cache` for `~/.cargo/registry`
and `~/.cargo/git`. This caused **cross-VM mtime mismatch**: dependencies
cached on one runner had source timestamps that didn't match the target
directory fingerprints restored on a different runner, triggering full
recompilation.

Bundling `~/.cargo/registry/index`, `~/.cargo/registry/src`, and `~/.cargo/git`
into the same cache entry as `target/` ensures timestamps stay consistent.

### Why `registry/cache/` is excluded from cache paths

The `~/.cargo/registry/cache/` directory contains downloaded `.crate` tarballs
(~80 MB). These are re-downloadable and already extracted into `registry/src/`.
Excluding them from cache save paths reduces cache size. A safety-net step also
explicitly deletes them before save in case paths change in the future.

### Why `.pdb` files are stripped before cache save

Windows Rust builds produce `.pdb` debug symbol files (~400 MB total across
three target directories). These are not needed for CI test or clippy runs.
Stripping them before cache save reduces cache size by roughly 30%.

### Why the unified target cache keeps both clippy and shared dev artifacts

The reviewer considered stripping `target/clippy` or the shared `target/dev`
artifacts before saving. This was **rejected** because:

- `target/clippy` materially reduces clippy warm-run time.
- `target/dev` is shared by both test and CLI build, so stripping it would force
  the later build step to redo work the test step already paid for.
- The `.pdb` strip already addresses the majority of cache size overhead.
- The unified cache (~1.7-2.5 GB after stripping) is well within GitHub's
  10 GB per-repo cache limit.

---

## Cache Strategy

### Cache key design

```
{runner.os}-rust-target-v6-main-{rust-version}-{cargo-manifests}-{toolchain-config}
```

Components:
- **`runner.os`**: Prevents cross-OS cache restoration.
- **`v6`**: Manual version bump to invalidate stale caches when the cache
  structure changes. History: v2 (initial), v3 (bundled deps), v4 (added mtime),
  v5 (consolidated jobs + stripping), v6 (shared `target/dev` for test + build).
- **`rust-version`**: Full `release-commit-host` from `rustc -Vv`. Invalidates
  on toolchain updates.
- **`cargo-manifests`**: Hash of all `Cargo.toml` and `Cargo.lock` files.
  Invalidates when dependencies change.
- **`toolchain-config`**: Hash of toolchain and cargo config files. Invalidates
  on build configuration changes.

### Cache save policy

- **Only on `main`**: PR branches never save caches, preventing cache pollution.
- **Only on miss**: If the exact key was restored, no save occurs (GitHub caches
  are immutable).
- **Prefix fallback**: `restore-keys: {runner.os}-rust-target-v6-main-` allows
  partial cache hits when only manifests or configs change.

### LFS cache

Documented separately in [lfs-bandwidth-optimization.md](lfs-bandwidth-optimization.md).
Key points: cross-run cache with `enableCrossOsArchive: true`, content-addressed
key from `git lfs ls-files`, restore-or-pull in the Windows Rust job, and save on
`main` cache miss.

---

## Security Hardening

### Least-privilege permissions

```yaml
permissions:
  contents: read
```

The workflow only needs read access to repository contents. Cache operations use
a separate Actions Runtime Token, not the `GITHUB_TOKEN` contents scope.

### Concurrency control

```yaml
concurrency:
  group: ci-${{ github.ref }}
  cancel-in-progress: ${{ github.ref != 'refs/heads/main' }}
```

- **PR branches**: Rapid pushes cancel stale runs, saving Windows runner minutes.
- **`main` branch**: Runs complete to preserve cache-save opportunities and full
  CI signal. GitHub Actions caches are atomic (partial writes never persist), so
  cancellation cannot corrupt caches.

### Action pinning

- **Third-party actions** (`chetan/git-restore-mtime-action`): Pinned to full
  commit SHA for supply-chain safety.
- **GitHub first-party actions** (`actions/checkout`, `actions/cache`, etc.):
  Pinned to major version tags. These are maintained by GitHub and auto-updated
  by Dependabot.
- **`dtolnay/rust-toolchain@stable`**: Uses `@stable` as the idiomatic ref per
  the action's documentation — it derives the toolchain channel from the ref
  name.

### Job timeouts

Every job has an explicit `timeout-minutes` to prevent hung processes from
burning runner minutes (default GitHub timeout is 6 hours):

| Job | Timeout |
|-----|---------|
| `rust` | 50 min |
| `typescript-tests` | 10 min |
| `contract-validation` | 10 min |
| `desktop-ipc-boundary` | 5 min |

---

## IPC Smoke Test Retry

The IPC smoke test runs at the end of the `rust` job and exercises the full
Core ↔ Agent WebSocket handshake on Windows. This test can be flaky due to
process startup timing on CI runners.

The retry pattern uses three steps:

1. **Smoke test** (`continue-on-error: true`): Runs the test. If it fails,
   `outcome` is `failure` but the job continues.
2. **Retry** (`if: steps.smoke.outcome == 'failure'`): Runs only if the first
   attempt failed.
3. **Gate** (`if: smoke failed && retry failed`): Fails the job only if both
   attempts failed. This prevents a single transient failure from blocking the
   pipeline while still catching real breakages.

Without `continue-on-error: true` on the first step, GitHub Actions would skip
the retry step entirely (the default `if:` has an implicit `success()` wrapper).

## VR Verification Expansion

The Protocol v4 VR shared-memory rollout adds one cross-language boundary that the current CI job
graph does not exercise directly: the checked-in C ABI plus the OpenXR reader's snapshot-copy
logic.

The implemented follow-through is:

1. Keep Rust-side VR SHM tests in the existing `rust` job. Those tests already belong beside the
  producer implementation and should continue to run as part of the workspace `cargo test`
  surface.
2. A targeted OpenXR smoke phase now runs in the same Windows `rust` job after Rust tests pass.
  The phase configures `openxr-layer/`, builds `shmem_smoke`, and runs `ctest -R shmem_smoke`.
  Keeping this in the existing Windows job avoids provisioning a second Windows runner only to
  validate the consumer-side protocol seam.
3. Preserve the current `contract-validation` and desktop checks as the enforcement point for
  schema drift and the desktop health contract. The VR rollout's frontend surface is small enough
  that a dedicated VR-only TypeScript job would add complexity without better signal.
4. If the OpenXR smoke build proves too expensive for every PR, keep the compile-and-smoke path on
  normal PR CI and move any heavier contention or soak variants into either a nightly workflow or
  a manually triggered workflow. The merge gate should still cover the fast smoke path.
5. Treat the local verification guide as part of CI design. Any command added to CI for the VR
  rollout should also be listed in [../getting-started.md](../getting-started.md) so failures are
  reproducible without reconstructing the workflow from YAML.

This keeps the verification model modular:

- Rust correctness and conformance stay with the producer crate
- C or C++ ABI and consumer smoke stay with the OpenXR layer
- schema and desktop contract checks stay with the existing contract and frontend lanes
- docs remain the operator-facing source for reproducing the same verification locally

---

## Cost Profile

| Metric | Before (v4, 3 parallel jobs) | After (v6, consolidated) |
|--------|------------------------------|--------------------------|
| Windows jobs | 3 parallel + ipc-smoke | 1 sequential job |
| LFS restores per warm run | 4 Windows checkouts | 1 Windows checkout |
| Billable minutes | High repeated Windows overhead | Lower repeated Windows overhead |
| Cache entries | 3 separate (clippy/test/build) | 1 unified (`clippy` + shared `dev`) |
| Cache size | ~1.2 GB × 3 | ~1.7-2.5 GB × 1 |

The trade-off: less isolation between build and smoke phases in exchange for
lower LFS and VM overhead.

---

## Optimization History

| Date | Change | Impact |
|------|--------|--------|
| 2026-03 | Restore/save LFS cache in consolidated Rust job | Single Windows LFS restore per run |
| 2026-03-15 | Bundle deps with target cache (v3 keys) | Eliminated cross-VM mtime mismatch recompilation |
| 2026-03-15 | Fix `vaicom_live_test` `CARGO_BIN_EXE_` | 440s → 0.01s (removed nested `cargo run`) |
| 2026-03-15 | Add `git-restore-mtime` (v4 keys) | Eliminated workspace crate recompilation |
| 2026-03-15 | Consolidate 3 Rust jobs + cache strip (v5 keys) | ~42% billable minute reduction |
| 2026-03-16 | Fold IPC smoke into `rust` job | Removed extra Windows VM, artifact hop, and duplicate LFS restore |
| 2026-03-16 | Share `target/dev` across test + CLI build (v6 keys) | Reuses test outputs in the later CLI build step |
| 2026-03-15 | Add concurrency, permissions, timeouts, smoke retry fix | Security hardening + cost guardrails |

---

## Composite Actions

### `.github/actions/restore-lfs-cache`

Reusable composite action used by the `rust` job. It generates a deterministic
LFS object ID list, attempts cache restore, and falls back to `git lfs pull` on
miss or `git lfs checkout` on hit (local-only, no network). See
[lfs-bandwidth-optimization.md](lfs-bandwidth-optimization.md).

---

## Reviewed and Rejected Alternatives

| Alternative | Why rejected |
|-------------|-------------|
| `sccache` for Rust compilation caching | [Mozilla/sccache#238](https://github.com/Mozilla-Actions/sccache-action/issues/238): config-only mode broken, forced downloads on every run |
| Strip `target/clippy` or shared `target/dev` from cache | Forces warm-run recompilation in the most expensive Windows steps |
| SHA-pin GitHub first-party actions | Maintenance cost outweighs risk for GitHub-maintained actions; Dependabot handles version updates |
| Keep standalone `ipc-smoke` Windows job | Extra LFS restore and artifact hop outweighed the isolation benefit |
| Merge `typescript-tests` and `contract-validation` | Parallel execution is more valuable than saving one `npm ci` |
