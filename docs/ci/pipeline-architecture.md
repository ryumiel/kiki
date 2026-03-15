# CI Pipeline Architecture

## Overview

The CI pipeline validates every push to `main` and every pull request. It runs
Rust static analysis, tests, and binary builds on Windows (the target platform),
TypeScript tests and contract validation on Linux, and a cross-language IPC smoke
test that exercises the full Core ↔ Agent handshake.

**Workflow file:** [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml)

---

## Job Topology

```
                  hydrate-lfs  (ubuntu, LFS cache seeder)
                       |
                       v
           rust (clippy+test+build)   typescript-tests  contract-validation  desktop-ipc-boundary
              [windows, 30 min]       [ubuntu, 10 min]   [ubuntu, 10 min]     [ubuntu, 5 min]
                       |                     |
                       v                     v
                    ipc-smoke (needs rust + typescript-tests)
                    [windows, 15 min]
```

- `hydrate-lfs` runs on a cheap Ubuntu runner to seed the cross-OS LFS cache.
- `rust` runs all Rust work in a single Windows job to minimize billable minutes.
- `typescript-tests`, `contract-validation`, and `desktop-ipc-boundary` run on
  Ubuntu with no LFS dependency.
- `ipc-smoke` gates on both `rust` (for the CLI binary artifact) and
  `typescript-tests` (quality gate, not data dependency).

---

## Design Decisions and Rationale

### Why one consolidated Rust job instead of three parallel jobs

Windows runners bill at a **2x multiplier** on GitHub Actions. The previous
three-job layout (`rust-clippy`, `rust-core-tests`, `rust-cli-build`) ran in
parallel but each paid full overhead: checkout, LFS restore, mtime restore,
toolchain install, and cache download. With 90-94% overhead per job versus
useful work, consolidation trades ~40 seconds of wall time for a ~42% reduction
in billable minutes.

Each cargo command uses a separate `CARGO_TARGET_DIR` (`target/clippy`,
`target/test`, `target/build`) to prevent compilation artifact interference
between clippy, test, and release profiles. These are set as step-level `env:`
variables rather than job-level.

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

### Why the unified target cache keeps all three target directories

The reviewer considered stripping `target/clippy` and `target/test` before
saving, keeping only `target/build`. This was **rejected** because:

- Each target directory contains independently compiled artifacts for different
  profiles (clippy, test, and build flags differ).
- Stripping them would force full recompilation for 2 of 3 steps on every
  subsequent run, adding 6-10 minutes — negating the entire purpose of caching.
- The `.pdb` strip already addresses the majority of cache size overhead.
- The unified cache (~1.7-2.5 GB after stripping) is well within GitHub's
  10 GB per-repo cache limit.

---

## Cache Strategy

### Cache key design

```
{runner.os}-rust-target-v5-main-{rust-version}-{cargo-manifests}-{toolchain-config}
```

Components:
- **`runner.os`**: Prevents cross-OS cache restoration.
- **`v5`**: Manual version bump to invalidate stale caches when the cache
  structure changes. History: v2 (initial), v3 (bundled deps), v4 (added mtime),
  v5 (consolidated jobs + stripping).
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
- **Prefix fallback**: `restore-keys: {runner.os}-rust-target-v5-main-` allows
  partial cache hits when only manifests or configs change.

### LFS cache

Documented separately in [lfs-bandwidth-optimization.md](lfs-bandwidth-optimization.md).
Key points: cross-OS cache with `enableCrossOsArchive: true`, content-addressed
key from `git lfs ls-files`, hydrate-lfs job guarantees at most one LFS download
per workflow run.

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
| `hydrate-lfs` | 10 min |
| `rust` | 50 min |
| `typescript-tests` | 10 min |
| `contract-validation` | 10 min |
| `desktop-ipc-boundary` | 5 min |
| `ipc-smoke` | 15 min |

---

## IPC Smoke Test Retry

The IPC smoke test exercises the full Core ↔ Agent WebSocket handshake on
Windows. This test can be flaky due to process startup timing on CI runners.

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

---

## Artifact Flow

The CLI binary flows through the pipeline as a GitHub Actions artifact:

```
rust job:  cargo build → target/build/debug/kiki-cli.exe
              ↓
           upload-artifact (name: cli-binary, retention: 1 day)
              ↓
ipc-smoke: download-artifact → target/debug/kiki-cli.exe
              ↓
           run-ipc-smoke.ps1 -BinaryPath "target/debug/kiki-cli.exe"
```

The upload step uses `if-no-files-found: error` to fail fast if the binary
wasn't produced, rather than letting the smoke test discover it later.

---

## Cost Profile

| Metric | Before (v4, 3 parallel jobs) | After (v5, consolidated) |
|--------|------------------------------|--------------------------|
| Windows jobs | 3 parallel + ipc-smoke | 1 sequential + ipc-smoke |
| Wall time (warm cache) | ~5.4 min | ~6 min (+40s) |
| Billable min/run | ~19 min (Windows 2x) | ~11 min (est. 42% reduction) |
| Cache entries | 3 separate (clippy/test/build) | 1 unified |
| Cache size | ~1.2 GB × 3 | ~1.7-2.5 GB × 1 |

The trade-off: slightly longer wall time, significantly lower cost.

---

## Optimization History

| Date | Change | Impact |
|------|--------|--------|
| 2026-03 | LFS cache hydration (`hydrate-lfs` job) | 652 MB → 0 MB LFS bandwidth per run |
| 2026-03-15 | Bundle deps with target cache (v3 keys) | Eliminated cross-VM mtime mismatch recompilation |
| 2026-03-15 | Fix `vaicom_live_test` `CARGO_BIN_EXE_` | 440s → 0.01s (removed nested `cargo run`) |
| 2026-03-15 | Add `git-restore-mtime` (v4 keys) | Eliminated workspace crate recompilation |
| 2026-03-15 | Consolidate 3 Rust jobs + cache strip (v5 keys) | ~42% billable minute reduction |
| 2026-03-15 | Add concurrency, permissions, timeouts, smoke retry fix | Security hardening + cost guardrails |

---

## Composite Actions

### `.github/actions/restore-lfs-cache`

Reusable composite action shared by `hydrate-lfs`, `rust`, and `ipc-smoke`.
Generates a deterministic LFS object ID list, attempts cache restore, and falls
back to `git lfs pull` on miss or `git lfs checkout` on hit (local-only, no
network). See [lfs-bandwidth-optimization.md](lfs-bandwidth-optimization.md).

---

## Reviewed and Rejected Alternatives

| Alternative | Why rejected |
|-------------|-------------|
| `sccache` for Rust compilation caching | [Mozilla/sccache#238](https://github.com/Mozilla-Actions/sccache-action/issues/238): config-only mode broken, forced downloads on every run |
| Strip `target/clippy` and `target/test` from cache | Forces full recompilation for 2/3 steps; adds 6-10 min per run |
| SHA-pin GitHub first-party actions | Maintenance cost outweighs risk for GitHub-maintained actions; Dependabot handles version updates |
| Remove `hydrate-lfs` serialization | ~30s overhead justified by guaranteed single LFS download per run |
| Merge `typescript-tests` and `contract-validation` | Parallel execution is more valuable than saving one `npm ci` |
