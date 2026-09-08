# LFS Bandwidth Optimization for CI

## Problem

A fresh checkout with `lfs: true` downloads the LFS objects needed for the
checked-out revision. Historically, multiple jobs could each pull that set
directly, driving unnecessary bandwidth usage. The current pipeline gives
cache-seeding responsibility to the Ubuntu `hydrate-lfs` job. The downstream
`rust`, `typescript-tests`, `desktop-tests`, `contract-validation`, and `e2e`
jobs restore the resulting cache, with a `git lfs pull` fallback on a miss.

GitHub provides limited monthly LFS bandwidth quotas: **10 GiB for Free and Pro
accounts**, and **250 GiB for Team and Enterprise Cloud**. Repeated CI downloads
count against the repository owner's bandwidth allowance.

> **Source**: [About billing for Git Large File Storage](https://docs.github.com/billing/managing-billing-for-git-large-file-storage/about-billing-for-git-large-file-storage)

## LFS inventory

The initial March 2026 inventory below covers the Vosk and DCS-BIOS assets used
to estimate the original bandwidth savings. It is not the complete current
inventory: later migrations added audio assets and binary contract fixtures.
Run `git lfs ls-files -s` for the current tracked files and sizes.

| File | Size | Needed by |
|------|------|-----------|
| `third_party/vosk-win64-0.3.45/libstdc++-6.dll` | 27 MB | `rust` build + smoke |
| `third_party/vosk-win64-0.3.45/libvosk.dll` | 26 MB | `rust` build + smoke |
| `third_party/vosk-model-small-en-us-0.15/graph/Gr.fst` | 24 MB | `rust` smoke |
| `third_party/vosk-model-small-en-us-0.15/graph/HCLr.fst` | 22 MB | `rust` smoke |
| `test-data/dcs-bios/dcsbios_data_cold_start_takeoff_land_full.json` | 20 MB | `rust` tests |
| `third_party/vosk-win64-0.3.45/libvosk.lib` | 16 MB | `rust` clippy + build |
| `third_party/vosk-model-small-en-us-0.15/am/final.mdl` | 16 MB | `rust` smoke |
| `third_party/vosk-model-small-en-us-0.15/ivector/final.ie` | 8.3 MB | `rust` smoke |
| `test-data/dcs-bios/F-14-runtime.json` | 2.7 MB | `rust` tests |
| `third_party/vosk-win64-0.3.45/libgcc_s_seh-1.dll` | 606 KB | `rust` build + smoke |
| `third_party/vosk-win64-0.3.45/libwinpthread-1.dll` | 367 KB | `rust` build + smoke |
| `third_party/vosk-model-small-en-us-0.15/ivector/final.dubm` | 168 KB | `rust` smoke |
| `test-data/dcs-bios/dcsbios_data.json` | 79 KB | `rust` tests |
| **Total** | **~163 MB** | |

These break into three groups:

- **Vosk runtime libraries** (`vosk-win64-0.3.45/`): ~70 MB -- DLLs and import lib
  for the speech recognition engine.
- **Vosk speech model** (`vosk-model-small-en-us-0.15/`): ~70 MB -- acoustic model,
  graph FSTs, i-vector extractor files.
- **DCS-BIOS test data** (`test-data/dcs-bios/`): ~23 MB -- JSON fixtures for
  `kiki-core` and `kiki-dcs` unit tests.

## Solution: Actions-cache-backed LFS with dedicated hydrate job

Instead of downloading LFS objects from the remote LFS server on every run, we cache
the local `.git/lfs` object store using `actions/cache`. A dedicated `hydrate-lfs`
job on ubuntu restores `.git/lfs`, falls back to `git lfs pull` on a miss, and saves
the populated cache. All LFS-consuming jobs depend directly or transitively on
`hydrate-lfs`. Exact cache hits use `git lfs checkout` with no LFS download;
misses still use `git lfs pull`. Only `hydrate-lfs` saves the cache.

> **Reference**: [Dependency caching -- GitHub Docs](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching)

### Composite action

A reusable composite action at `.github/actions/restore-lfs-cache/action.yml`
encapsulates the restore-or-pull pattern:

```
checkout (lfs: false)          no LFS download at clone time
        |
        v
git lfs ls-files -l            generate deterministic OID list
        |
        v
actions/cache/restore          try to restore .git/lfs from cache
        |
   +---------+---------+
   |                   |
cache hit           cache miss
   |                   |
git lfs checkout    git lfs pull
(local only,        (downloads from LFS server,
 no network)         populates .git/lfs)
   |                   |
   +---------+---------+
             |
             v
      working tree ready
```

The restore-or-pull logic lives in the reusable composite action at
`.github/actions/restore-lfs-cache/action.yml`. A dedicated `hydrate-lfs` job
runs the composite action and saves the cache on miss; all LFS-consuming jobs
depend on it directly or transitively and use the same restore-or-pull logic.
In the topology below, "restore only" means the job does not save a cache.

### Workflow topology

```
hydrate-lfs (ubuntu, save-on-miss)
  ├── rust (self-hosted Windows, restore only)
  ├── typescript-tests (ubuntu, restore only)
  ├── desktop-tests (ubuntu, restore only)
  ├── contract-validation (ubuntu, restore only, also needs rust)
  └── e2e (self-hosted Windows, restore only, also needs rust)

style (no LFS)
desktop-ipc-boundary (no LFS)
```

### Cache key design

```
lfs-v1-<hash of .lfs-assets-id>
```

- `.lfs-assets-id` is generated by `git lfs ls-files -l | awk '{print $1}' | sort`,
  producing a sorted list of LFS object IDs (SHA-256 content hashes).
- The key changes when the sorted object ID list changes. Renaming a file without
  changing its content leaves the key unchanged.
- A `restore-keys: lfs-v1-` prefix fallback allows partial cache restoration when
  only some LFS objects changed. On partial hit, `git lfs pull` downloads only the
  missing objects (delta fetch).

### Cache save policy

The cache is saved in the `hydrate-lfs` job on any cache miss:

```yaml
- name: Save LFS cache
  if: steps.lfs.outputs.cache-hit != 'true'
  uses: actions/cache/save@v5
  with:
    path: .git/lfs
    key: lfs-v1-${{ hashFiles('.lfs-assets-id') }}
    enableCrossOsArchive: true
```

- **Save on miss**: ensures the cache is warm for future runs without rewriting an
  immutable cache key.
- **Skip on hit**: avoids redundant writes when cache is already current. GitHub
  caches are immutable; saving with an existing key is a no-op.
- **Shared key**: matching LFS object lists produce the same key across runners,
  subject to GitHub's cache scope restrictions.
- **Save scope**: saving is not restricted to `main`. Push runs save in their
  branch scope; pull-request runs save under `refs/pull/.../merge`, reusable by
  that PR but not by its base branch or other PRs.
- **Lookup scope**: runs can restore caches from their own scope and the default
  branch; PR runs can also restore from their base branch. A PR cache does not
  warm the cache for a later `main` run.

### Jobs affected

| Job | Before | After |
|-----|--------|-------|
| `hydrate-lfs` (ubuntu) | — | `restore-lfs-cache` + save-on-miss |
| `rust` (clippy+test+build+ipc-smoke) | repeated Windows LFS pulls across build and smoke jobs | `restore-lfs-cache` (restore only, depends on `hydrate-lfs`) |
| `typescript-tests` | no LFS needed | `restore-lfs-cache` (needs `rio/test-data/*.wav`) |
| `desktop-tests` | no LFS needed | `restore-lfs-cache` (needs `desktop/src/assets/voices/*.opus`) |
| `contract-validation` | no LFS needed | `restore-lfs-cache` (needs `contracts/fixtures/*.bin`) |
| `e2e` (Playwright) | no LFS needed | `restore-lfs-cache` (restore only, depends on `rust` → `hydrate-lfs`) |

The `style` and `desktop-ipc-boundary` jobs do not use LFS files.

## Bandwidth impact

| Scenario | Before | After |
|----------|--------|-------|
| Exact cache hit in every consumer | Full checked-out LFS set per fresh job | **0 MB** from the LFS server |
| Cold cache | Full checked-out LFS set per fresh job | Missing objects downloaded by `hydrate-lfs`; consumers normally restore its cache |
| LFS content changed | Full checked-out LFS set per fresh job | Only missing objects downloaded after a partial cache restore |

Cache eviction, scope restrictions, or failed cache saves can also make downstream
jobs fall back to LFS downloads.

## Latency impact

Typical overhead:

- **Cache hit** (common case): a few seconds for cache restore + `git lfs checkout`.
- **Cache miss**: download missing objects from the LFS server, then save in
  `hydrate-lfs` under the workflow run's branch or PR merge-ref scope. Transfer
  time depends on the missing payload and network throughput.

This avoids re-downloading the same LFS payload on every run while keeping the
workflow topology simple.

## Cache storage impact

- **Size**: depends on the objects retained in `.git/lfs`, including older objects
  carried over through partial restores; the historical ~163 MB inventory is not
  a current cache-size measurement.
- **Eviction**: caches unused for more than seven days are removed. Storage
  pressure can also evict recently used caches under GitHub's cache policy.
- **No impact on artifact storage**: this uses `actions/cache`, not
  `actions/upload-artifact`.

## How build scripts handle missing vosk

`crates/kiki-speech/build.rs` fails fast on Windows when `vosk-recognition` is
enabled and any required Vosk runtime or linker asset is missing, is not a regular
file, or is still an unmaterialized Git LFS pointer. It watches all five inputs so
materializing them can retrigger the build, then refreshes the runtime DLL copies
whenever the build script runs. The error identifies the invalid path, gives the
default-path recovery commands (`git lfs pull` or
`scripts/download-vosk.ps1 -Force`), and tells custom `VOSK_LIB_DIR` users to
materialize that directory or unset the override. The build script never downloads
assets itself.

The workspace-root `build.rs` retains its independent graceful-copy behavior for a
missing Vosk directory:

```rust
fn copy_vosk_dlls_to_target(vosk_dir: &str) {
    let vosk_path = Path::new(vosk_dir);
    if !vosk_path.exists() {
        return;  // no-op when vosk not present
    }
    // ... copy DLLs to target dir
}
```

That root behavior does not make `kiki-speech` tolerant of an incomplete checkout.
An LFS cache or checkout failure must be corrected before the Vosk-enabled speech
build can proceed.

## Future optimization opportunities

1. **Skip LFS for clippy step**: The current Windows `kiki-speech` build script
   validates Vosk assets even during Clippy, before linking. Skipping those assets
   would fail validation; the consolidated job also needs them for tests, builds,
   and IPC smoke.

2. **Selective LFS pull**: Per-job subsets would require changing the shared
   cache design and accounting for each consumer's assets. The current action
   restores the shared object store and materializes files for the checkout.

3. **Remove vosk from LFS entirely**: The `scripts/download-vosk.ps1` script already
   downloads vosk from upstream releases. CI could use this script instead of LFS,
   eliminating vosk from LFS tracking entirely. GitHub Releases have **no bandwidth
   quota**, making this the cleanest long-term option for large vendor blobs that
   rarely change. Trade-off: adds an external download dependency (GitHub Releases
   for vosk-api + alphacephei.com for model) and requires pinned checksums for
   reproducibility.

4. ~~**VAICOM-Community submodule**~~: Removed. VAICOM Lua files are now embedded
   at compile time from `scripts/vaicom-lua/`. No submodule checkout is needed in
   CI or locally.
