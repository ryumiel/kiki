# LFS Bandwidth Optimization for CI

## Central preparation and consumers

The ordinary [CI workflow](../../.github/workflows/ci.yml) selects `hydrate-lfs`
whenever a selected job needs product assets. It checks out the selector's exact
commit, prepares the shared object cache, and finishes source preparation before
LFS consumers start. Windows Rust checks, Linux fixture production, Rio tests
and contract validation depend on successful central hydration. Required failure,
cancellation, missing results or unexpected skips fail Code Gate. An unselected
hydration job is legitimate only when no selected consumer needs assets.

Each consumer uses the same selected commit and
[shared action](../../.github/actions/restore-lfs-cache/action.yml). A central
runner's successful preparation cannot materialize another runner's filesystem.
On an exact cache hit, the action runs native `git lfs checkout`; on a miss or
unavailable cache, it runs `git lfs pull origin`. Normal local Git LFS filters
remain enabled. Fetch include/exclude settings are cleared for this committed
inventory. Native checkout can skip objects missing from local storage without
failing, so a batch `git lfs ls-files --json HEAD` availability observation
triggers one pull fallback for an incomplete exact hit. Remaining unavailable
objects or worktree assets fail preparation. This observes native size and
presence metadata; it is not an independent SHA verification of every byte.

Native Git LFS owns transfer and materialization. The former custom staging,
secondary object store, copy-back recovery and repeated per-file verifier are
retired. Consumer checks retain their correctness responsibilities: Windows Vosk
build guards reject missing, nonregular and pointer inputs; binary fixture
validation checks actual binary semantics. Generated unified-state JSON and
provenance remain an independent current-run artifact, never cache evidence.
There is no additional hypothetical corrupt-cache recovery protocol or retry
loop. Preserve preparation errors and source identity when investigating.

Formatting, IPC-boundary, selector, aggregate, documentation and browser checks
need no product assets. The Desktop frontend job is also independent: its
TypeScript, Vitest and Vite build pass with committed LFS files still pointers.
Native Tauri resource packaging belongs to the Windows workload and still needs
assets. Current non-documentation selection continues to run all correctness
jobs; this restoration does not narrow path coverage.

The complete asset inventory is owned by Git LFS. Use `git lfs ls-files -s` to
inspect current paths and sizes; historical totals do not measure cache size or
bandwidth.

## Source access and manual compatibility

Ordinary source preparation uses the checkout's read-only repository access for
LFS and required submodules. Immediately afterwards,
[credential cleanup](../../scripts/finish-ci-source.sh) removes persisted checkout
authentication before unrelated setup, builds or tests. Cleanup also runs after
preparation failure; a cleanup error fails the job. It removes only checked
checkout credential references and their regular files under the owned runner
temporary directory, including the pinned checkout action's v6 host/container
include paths. It never prints credential values or deletes unrelated files.
See [the pinned checkout implementation](https://github.com/actions/checkout/blob/d23441a48e516b6c34aea4fa41551a30e30af803/src/git-auth-helper.ts)
for the provider's credential layout.

Manual Apple, Windows, Linux collection and Linux Release workers retain pinned
authenticated native checkout hydration (`lfs: true`) with credential persistence
disabled and recursive submodules. Their redundant custom verifier call is
removed. They neither depend on ordinary central hydration nor fetch new assets
after checkout credential cleanup. Existing native setup, build, test, candidate
and receipt checks retain ownership of actual input correctness. Their owner,
first-attempt, execution-release checks, timeouts and deferred qualification
obligations remain unchanged; local tests do not qualify a manual workload.

## Cache publication and fallback

The shared action calculates the content-based key from sorted committed LFS
OIDs, including duplicate identities consistently across runners. The current
`lfs-objects-v2-` namespace stores only `.git/lfs/objects`. It excludes auxiliary
logs and temporary download state; the obsolete whole-store cache is not restored.
Current reviewed checkout and cache action pins are retained.

The selected central job is the sole ordinary cache publisher. After successful
preparation and credential cleanup, a non-exact hit may save prepared objects
using the same key and cross-OS archive setting as consumers. Publication is
best effort, including on ordinary pull requests under GitHub's cache scope.
The former main-only fixture publisher and its save helper are retired. Workers
retain native pull fallback when cache restore fails, misses or is incomplete;
cache availability cannot waive successful asset preparation.

GitHub's [cache documentation](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching)
owns scope, immutability and eviction. A successful central save does not promise
that a worker or later run can restore it. An incomplete immutable exact-key
archive can therefore require fallback again. LFS transfers and cache storage
remain distinct from diagnostic artifact retention, which follows each
workflow's upload policy.

## Performance and cost limits

Restoring this established producer/consumer graph is not a measured speedup.
Earlier removal of the central barrier had no controlled end-to-end benefit
measurement either. Central serialization, worker restore/checkout, native pull
fallback, cache compression/upload/storage and eviction all affect results.
Concurrent misses can still increase source transfers.

Use ordinary-run observations to record workflow feedback time, summed runner
minutes, central hydration duration, worker restore/checkout duration, cache
misses and fallback downloads, reliability and maintenance effort. Keep cache
state and source identity with timings; do not infer billing or causal speedups
from unmatched runs. Manual qualification remains a separate cost category. No
measurement-only run or paid benchmark is implied; the
[platform cache study](pipeline-architecture.md#hosted-compiler-cache) remains
separate from this restoration.
