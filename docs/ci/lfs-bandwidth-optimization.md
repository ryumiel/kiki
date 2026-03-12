# LFS Bandwidth Optimization for CI

## Problem

Every CI run that uses `actions/checkout` with `lfs: true` downloads **all** Git LFS
objects from the LFS server. With 4 Windows jobs each pulling the full LFS set, the
pipeline consumed approximately **652 MB of LFS bandwidth per CI run**.

GitHub provides limited monthly LFS bandwidth quotas: **10 GiB for Free and Pro
accounts**, and **250 GiB for Team and Enterprise Cloud**. At 652 MB per run, even a
modest development cadence can consume a meaningful portion of the quota.

> **Source**: [About billing for Git Large File Storage](https://docs.github.com/billing/managing-billing-for-git-large-file-storage/about-billing-for-git-large-file-storage)

## LFS inventory

The following files are tracked by Git LFS in this repository (as of 2026-03):

| File | Size | Needed by |
|------|------|-----------|
| `third_party/vosk-win64-0.3.45/libstdc++-6.dll` | 27 MB | cli-build, ipc-smoke |
| `third_party/vosk-win64-0.3.45/libvosk.dll` | 26 MB | cli-build, ipc-smoke |
| `third_party/vosk-model-small-en-us-0.15/graph/Gr.fst` | 24 MB | ipc-smoke |
| `third_party/vosk-model-small-en-us-0.15/graph/HCLr.fst` | 22 MB | ipc-smoke |
| `test-data/dcs-bios/dcsbios_data_cold_start_takeoff_land_full.json` | 20 MB | core-tests |
| `third_party/vosk-win64-0.3.45/libvosk.lib` | 16 MB | clippy, cli-build |
| `third_party/vosk-model-small-en-us-0.15/am/final.mdl` | 16 MB | ipc-smoke |
| `third_party/vosk-model-small-en-us-0.15/ivector/final.ie` | 8.3 MB | ipc-smoke |
| `test-data/dcs-bios/F-14-runtime.json` | 2.7 MB | core-tests |
| `third_party/vosk-win64-0.3.45/libgcc_s_seh-1.dll` | 606 KB | cli-build, ipc-smoke |
| `third_party/vosk-win64-0.3.45/libwinpthread-1.dll` | 367 KB | cli-build, ipc-smoke |
| `third_party/vosk-model-small-en-us-0.15/ivector/final.dubm` | 168 KB | ipc-smoke |
| `test-data/dcs-bios/dcsbios_data.json` | 79 KB | core-tests |
| **Total** | **~163 MB** | |

These break into three groups:

- **Vosk runtime libraries** (`vosk-win64-0.3.45/`): ~70 MB -- DLLs and import lib
  for the speech recognition engine.
- **Vosk speech model** (`vosk-model-small-en-us-0.15/`): ~70 MB -- acoustic model,
  graph FSTs, i-vector extractor files.
- **DCS-BIOS test data** (`test-data/dcs-bios/`): ~23 MB -- JSON fixtures for
  `kiki-core` and `kiki-dcs` unit tests.

## Solution: Actions-cache-backed LFS with hydration job

Instead of downloading LFS objects from the remote LFS server on every run, we cache
the local `.git/lfs` object store using `actions/cache`. A dedicated **`hydrate-lfs`**
job runs first to ensure the cache is warm before downstream jobs start. Subsequent
runs restore from cache and use `git lfs checkout` to populate the working tree --
**zero LFS network traffic**.

### Why a dedicated hydration job?

GitHub Actions cache is designed for **cross-run** reuse: a new cache entry is
available to other jobs only after it is saved (via `actions/cache/save`). If four
parallel jobs all miss cache on the same run, they each independently download the
full LFS set -- no same-run sharing occurs.

The `hydrate-lfs` job solves this by serializing the cache population:

1. `hydrate-lfs` runs first (on a fast `ubuntu-latest` runner).
2. It restores from cache or downloads LFS objects on a miss.
3. On miss, it saves the populated `.git/lfs` to cache.
4. Downstream Windows jobs (`needs: [hydrate-lfs]`) start and restore from the
   now-warm cache.

This guarantees that **at most one LFS download** occurs per workflow run, even on a
cold cache.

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

Both the `hydrate-lfs` job and downstream consumer jobs use this same action. The
difference is that only `hydrate-lfs` performs the cache save.

### Workflow topology

```
                  hydrate-lfs  (ubuntu, cache save)
                 /     |     \
                v      v      v
  rust-clippy  core-tests  cli-build   typescript-tests  contract-validation  desktop-ipc-boundary
        \          |          /              |
         v         v         v              v
                ipc-smoke (needs all four)
```

### Cache key design

```
lfs-v1-<hash of .lfs-assets-id>
```

- `.lfs-assets-id` is generated by `git lfs ls-files -l | cut -d' ' -f1 | sort`,
  producing a sorted list of LFS object IDs (SHA-256 content hashes).
- The key changes **only** when an LFS-tracked file is added, removed, or updated.
- A `restore-keys: lfs-v1-` prefix fallback allows partial cache restoration when
  only some LFS objects changed. On partial hit, `git lfs pull` downloads only the
  missing objects (delta fetch).

### Cache save policy

The cache is saved in the `hydrate-lfs` job on cache miss:

```yaml
- name: Save LFS cache
  if: steps.lfs.outputs.cache-hit != 'true'
  uses: actions/cache/save@v5
  with:
    path: .git/lfs
    key: lfs-v1-${{ hashFiles('.lfs-assets-id') }}
    enableCrossOsArchive: true
```

- **Save on miss**: ensures the cache is warm for both downstream jobs in the same
  run and future runs.
- **Skip on hit**: avoids redundant writes when cache is already current. GitHub
  caches are immutable; saving with an existing key is a no-op.
- **Shared key**: all consumer jobs use the same content-addressed cache key, so the
  single save serves every job.
- **Branch scoping**: GitHub cache lookup searches the current branch first, then
  falls back to the default branch (`main`). Caches saved on `main` are available to
  all feature branches. Caches saved on feature branches are scoped to that branch.

### Jobs affected

| Job | Before | After |
|-----|--------|-------|
| *(new)* `hydrate-lfs` | -- | restore + pull + save (ubuntu-latest) |
| `rust-clippy` | `lfs: true` (~163 MB) | `needs: hydrate-lfs` + `restore-lfs-cache` (0 MB on hit) |
| `rust-core-tests` | `lfs: true` (~163 MB) | `needs: hydrate-lfs` + `restore-lfs-cache` (0 MB on hit) |
| `rust-cli-build` | `lfs: true` (~163 MB) | `needs: hydrate-lfs` + `restore-lfs-cache` (0 MB on hit) |
| `ipc-smoke` | `lfs: true` (~163 MB) | `needs: hydrate-lfs` + `restore-lfs-cache` (0 MB on hit) |

Jobs that do not use LFS (`typescript-tests`, `contract-validation`,
`desktop-ipc-boundary`) are unchanged and run in parallel with `hydrate-lfs`.

## Bandwidth impact

| Scenario | Before | After |
|----------|--------|-------|
| Typical CI run (cache warm) | ~652 MB | **0 MB** |
| Cold cache (first run or cache evicted) | ~652 MB | **~163 MB** (hydrate-lfs downloads once, rest hit cache) |
| LFS content changed | ~652 MB | **~163 MB** (hydrate-lfs downloads new set, saves for downstream) |

Since vosk binaries, vosk model, and test-data change very rarely, the cache will be
warm for nearly every CI run.

## Latency impact

The `hydrate-lfs` job adds a serial dependency for the three Rust jobs. Typical
overhead:

- **Cache hit** (common case): ~15-25 seconds (ubuntu runner startup + checkout +
  cache restore + lfs checkout).
- **Cache miss** (rare): ~30-60 seconds (adds ~163 MB download from LFS server).

This is offset by the removal of per-job LFS downloads, which previously added
~10-30 seconds each to the four Windows jobs.

## Cache storage impact

- **Size**: ~163 MB in Actions cache (well within the 10 GB per-repo limit).
- **Eviction**: LRU-based. As long as CI runs regularly (at least once per 7 days),
  the LFS cache will not be evicted.
- **No impact on artifact storage**: this uses `actions/cache`, not
  `actions/upload-artifact`.

## How the build.rs handles missing vosk

Both `build.rs` (workspace root) and `crates/kiki-speech/build.rs` gracefully handle
a missing vosk directory:

```rust
fn copy_vosk_dlls_to_target(vosk_dir: &str) {
    let vosk_path = Path::new(vosk_dir);
    if !vosk_path.exists() {
        return;  // no-op when vosk not present
    }
    // ... copy DLLs to target dir
}
```

This means if the LFS cache fails for any reason, the build.rs will not panic -- it
simply skips the DLL copy step. The build itself may still succeed if the linker can
find the import library through other means, or fail gracefully with a clear linker
error.

## Future optimization opportunities

1. **Skip LFS for `rust-clippy`**: `cargo clippy` performs type checking and linting
   without linking. The `rustc-link-search` directive emitted by build.rs is ignored
   since no binary is produced. If confirmed to work without LFS, this job could drop
   the `restore-lfs-cache` step entirely.

2. **Selective LFS pull per job**: Instead of pulling all ~163 MB, each job could
   pull only what it needs:
   - `rust-clippy`: `git lfs pull --include="third_party/vosk-win64-*/*.lib"` (~16 MB)
   - `rust-core-tests`: `git lfs pull --include="test-data/**"` (~23 MB)
   - `rust-cli-build`: `git lfs pull --include="third_party/vosk-win64-*/**"` (~70 MB)
   - `ipc-smoke`: `git lfs pull` (all ~163 MB)

   This would reduce cold-cache download sizes but adds maintenance burden. Not
   implemented since the hydration job already limits cold-cache downloads to a
   single ~163 MB pull.

3. **Remove vosk from LFS entirely**: The `scripts/download-vosk.ps1` script already
   downloads vosk from upstream releases. CI could use this script instead of LFS,
   eliminating vosk from LFS tracking entirely. GitHub Releases have **no bandwidth
   quota**, making this the cleanest long-term option for large vendor blobs that
   rarely change. Trade-off: adds an external download dependency (GitHub Releases
   for vosk-api + alphacephei.com for model) and requires pinned checksums for
   reproducibility.

4. **VAICOM-Community submodule**: Currently registered in `.gitmodules` but never
   initialized in CI (no workflow uses `submodules: true`). It does not contribute to
   CI LFS bandwidth. Consider removing the submodule entry separately if it is no
   longer needed as a development convenience.
