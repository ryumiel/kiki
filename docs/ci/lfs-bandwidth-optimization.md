# LFS Bandwidth Optimization for CI

## Consumer preparation

Every asset-consuming job prepares its own fresh private root checkout through
[the shared action](../../.github/actions/restore-lfs-cache/action.yml).
A different runner's successful preparation cannot materialize this filesystem.
The action restores cached objects when available and invokes
[the verifier](../../scripts/prepare-lfs-assets.sh) regardless of exact-hit
metadata. The existing `cache-hit` output means only that the exact cache key was
restored; it is not a byte-validity result.

The verifier reads committed pointers, checks OIDs and sizes, and preserves
already valid assets. It stages missing or corrupt bytes in owned scratch storage
before publishing verified files. A partial or corrupt cache seeds only verified
objects into an isolated store; one authorized source fetch supplies missing
bytes. Final materialization must match every committed pointer. Modified assets,
unsafe paths, shared Git worktrees and custom LFS storage are rejected rather
than overwritten. Scratch storage is removed on exit. The Windows Vosk build
script retains its independent missing-file, nonregular-file and pointer guards;
no build script downloads those dependencies implicitly.

The complete asset inventory is owned by Git LFS. Use `git lfs ls-files -s` to
inspect current paths and sizes; historical inventory totals do not measure
current cache size or bandwidth.

## Callers and source access

The ordinary [CI workflow](../../.github/workflows/ci.yml) retains preparation in
Windows Rust checks, Linux fixture production, Rio checks, Desktop checks and
contract checks. Desktop production builds include voice assets; contract
validation reads binary fixtures in addition to its generated JSON artifact.
Formatting, IPC-boundary checks, selectors and aggregates require no product
assets. Required fixture custody and verification still precede Rio and contract
consumption; cache bytes never substitute for the producer's artifact.

Ordinary source preparation uses the checkout's read-only repository access for
LFS and required submodules. Immediately afterwards,
[credential cleanup](../../scripts/finish-ci-source.sh) removes persisted checkout
authentication before repository setup, builds or tests. Cleanup also runs after
preparation failure; a cleanup error fails the job. It removes only checked
checkout credential references and their regular files under the owned runner
temporary directory, including the pinned checkout action's v6 host/container
include paths. It never prints credential values or deletes unrelated credential
files. See [the pinned checkout implementation](https://github.com/actions/checkout/blob/d23441a48e516b6c34aea4fa41551a30e30af803/src/git-auth-helper.ts)
for the provider's credential layout.

Manual Apple, Windows, Linux collection and Linux Release workers retain
pinned authenticated checkout hydration with credential persistence disabled.
They then invoke the same verifier on the prepared bytes before candidate setup.
They do not restore a second cache after authenticated hydration or receive new
credentials. Their existing owner, first-attempt, source and execution-release
checks, timeouts and proof obligations are unchanged. Local preparation does not
release or qualify any manual workload.

## Cache publication and recovery

The shared restore action uses the source-defined content-addressed key and
prefix. Its sorted committed OIDs include duplicate content identities
consistently across runners. The `lfs-objects-v2-` namespace stores only
`.git/lfs/objects`, separating these archives from the old whole-store cache.
It excludes restored auxiliary paths such as logs and temporary download state.
A new namespace begins cold; this change makes no warm-cache assumption.

There is no mandatory warming job. Consumers can start as soon as their actual
source or fixture prerequisites succeed. The Linux fixture producer is the sole
optional publisher: after successful source preparation, an exact default-branch
`main` push with a cache miss may run
[the save eligibility check](../../scripts/check-lfs-cache-save.sh). It verifies
current source identity and regular cache paths, rejects links, and hashes object
contents against their OID paths before allowing archive creation. Pull requests,
manual runs, off-main branches, stale checkouts and unsafe or corrupt object
stores cannot authorize a save. The pinned cache save remains best effort.

Cache restore, repair, eligibility and save failures may reduce reuse; they do
not waive final consumer byte verification. On source-fetch failure, already
verified staged bytes may still suffice. Missing final bytes fail the consumer
before setup or testing. There is no automatic retry loop, broad cache deletion,
modified-file overwrite or cache-based qualification credit. Preserve the job's
preparation error and source identity when investigating; do not interpret an
exact hit as evidence that recovery was unnecessary.

GitHub's [cache documentation](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching)
owns scope, immutability and eviction behavior. A successful save does not promise
that another run can restore it. LFS transfers and cache storage remain distinct
from diagnostic artifact retention; the latter follows each workflow's existing
upload policy.

## Performance and cost limits

Existing observations show a short warming job and additional cache restores in
consumers; they do not provide a controlled end-to-end comparison. Removing the
mandatory barrier reduces graph serialization without establishing a measured
wall-time, runner-minute, bandwidth or net-billing saving. A cold namespace or
several concurrent misses can increase source transfers. Cache verification,
compression, upload, storage and eviction also have costs.

Use routine PR wall time, summed runner minutes and execution frequency with
explicit cost assumptions when evaluating the resulting graph. Record actual
restore/save overhead and cache state. Manual qualification remains a separate
cost category. No measurement-only run or paid benchmark is implied; the
[platform cache study](pipeline-architecture.md#hosted-compiler-cache) remains
separate from this asset-preparation change.
