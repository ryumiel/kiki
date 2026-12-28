# CI Pipeline Architecture

## Overview

The CI workflow runs for pushes to `main` and `master` and for pull requests,
including documentation-only changes. It validates portable Rust on Linux and
retained Rust/native responsibilities on Windows, runs TypeScript and contract checks on Linux,
and exercises both the OpenXR shared-memory boundary and the Core ↔ Rio IPC
handshake.

**Workflow file:** [`.github/workflows/ci.yml`](../../.github/workflows/ci.yml)

Documentation checks run separately in the
[Documentation Gate workflow](../../.github/workflows/docs.yml), including for
Markdown changes below module directories; see Documentation Validation
Workflow below.

## Check responsibilities and staged rollout

The table defines the approved responsibilities. The
[ordinary workflow](../../.github/workflows/ci.yml) and
[selector and gate evaluator](../../scripts/ci-policy.mjs) own the implemented
jobs, exact selection and result checks. Names do not establish coverage or
server enforcement. Windows Checks retains all not-yet-replaced test invocations until the [coverage replacement conditions](../adr/ci-platform-ownership-and-merge-gates.md)
are accepted. Ordinary portable replacements use actual target/feature/test
coverage and passing required Linux/Windows checks on the same candidate; full
qualification is separate. This naming step
does not create a platform job merely to populate the table.

| Check | Purpose | Platform | Trigger | LFS need | Merge-enforcement role |
|---|---|---|---|---|---|
| [Dependency Audit](../../.github/workflows/audits.yml) | Dependency findings across the selected ecosystems | Linux | Independent audit policy: PR, default-branch push, schedule and manual entrypoint | No product assets for the current manifest/lockfile audits | Independent and actionable under the [audit policy](../guidelines/dependency-audit-guideline.md#8-independent-audit-reporting); no new Code Gate dependency or exception |
| [Documentation Gate](../../.github/workflows/docs.yml) | Required documentation validators, with conformance advisories kept distinct | Linux | Every PR and default-branch push; independent manual entrypoint | No product LFS assets; public submodule checkout for links is separate | Logical documentation gate; actual server requirements are observed separately |
| [Shared checks](../../.github/workflows/ci.yml) | Formatting, frontend tests, platform-independent contracts and IPC-boundary checks without platform duplication | Linux | Ordinary selection | Only assets actually consumed by the selected command; formatting, lint and boundary checks require none | Selected results feed Code Gate |
| [Linux Checks](../../scripts/ci-coverage.mjs) | Broad portable Rust coverage and independent current-run fixture production | Linux | Relevant portable and shared-input changes, subject to qualified ownership | Required test inputs must be materialized and verified in each consuming checkout; generated JSON fixtures use separate artifact custody | Required when selected under the accepted coverage policy; Linux Fixture alone is not broad portable qualification |
| [Windows Checks](../../.github/workflows/ci.yml) | Focused native behavior, integration and smokes; retain the full compatibility baseline until replacement is accepted | Windows | Relevant platform and shared-input changes; current selection is unchanged by naming | Required native assets in the consuming checkout | Selected required Windows results feed Code Gate; no premature coverage retirement |
| [macOS Checks](../../scripts/ci-lanes.json) | Only justified focused Apple compile or behavior checks | macOS ARM64 | Relevant owned platform and shared-input changes when a focused check is qualified | Only inputs consumed by that check | Required according to accepted selection; no full automatic Apple suite is added to fill a platform slot |
| [Code Gate](../../scripts/ci-policy.mjs) | One stable aggregate for shared and required platform responsibilities | Linux | Every PR and default-branch push | None | Intended correctness merge result; failed or missing required evidence fails, while validated permitted omission stays distinct |
| [Manual / Release Qualification](../../.github/workflows/release-qualification.yml) | Independently invocable heavy platform workloads and explicit RC orchestration | Workload-specific | Explicit manual or RC request only | Workload-specific verified inputs in each worker checkout | Requested proof fails closed; unrequested omission is neither qualification success nor an ordinary Code Gate failure |

Asset preparation runs in every consuming checkout after selected central
hydration. Cache success never substitutes for required assets. Existing native
qualification boundaries remain intact; further coverage-based lane narrowing
still requires accepted replacement evidence.
Shared Style Checks exercise pre-commit path selection in a temporary Git
repository. The test runs the Bash hook with stand-ins for downstream checks.
Shared checks do not move into platform suites merely to make those suites
look complete. The manual workloads retain independent entrypoints.

Selected `hydrate-lfs` prepares and publishes the shared object cache before
Windows Rust, Linux Rust, Linux fixture, Rio and contract workers start. Each consumer then
uses the [shared LFS action](../../.github/actions/restore-lfs-cache/action.yml)
on the same selected commit: native checkout on exact hits, native pull on
misses or incomplete caches. Asset-free style, Desktop frontend and IPC-boundary
checks remain independent. Native Tauri resources belong to the Windows job;
frontend TypeScript/Vitest/Vite checks pass with product assets still pointers.
Current Windows coverage, fixture provenance and scoped LFS authentication remain
required. This restoration supplies no measured speedup or bandwidth-saving
claim. See the [LFS operating guide](lfs-bandwidth-optimization.md) for source
access, native availability limits, cache publication and worker fallback.

Use [current enforcement observations](#current-enforcement-and-resource-observations)
and the [merge procedure](../../WORKFLOW.md#verifying-a-merge) to assess actual
required checks. Display names alone do not configure protection. Dependency
Audit keeps its existing independent enforcement and follow-up obligations.

Assess later changes using representative routine PR wall time, summed runner
minutes and execution frequency, with explicit cost assumptions. Include setup,
cache restore/save, compression, upload and storage overhead; account for manual
qualification separately. Unmeasured savings and unavailable billing stay
unknown. Linux/Apple compiler-cache studies follow stable workloads; hosted
Windows uses the existing pinned sccache/GHA setup without a benchmark campaign.

## Routine controller verification

Local controller verification is `npm run test:qualification`; both local
aggregate commands run it. The [root script](../../package.json) owns that file
list; ordinary PR/push CI uses its own explicit invocations in
[the workflow](../../.github/workflows/ci.yml). A local suite change does not by
itself change hosted work. It exercises fail-closed selection, caller/candidate
binding, missing/failed release artifacts, lifecycle errors and preserved Apple
workload validation.

Run `npm run test:compiler-cache` separately for changes to the routine cache
action. The Linux selector job runs this shell fixture when the cache action,
either caller workflow (`ci.yml` or `audits.yml`), the fixture, its npm command
file, or the selector implementation or tests change. The local aggregates
continue to run the other qualification and provenance checks.

The surviving routine checks protect current behavior: conservative gate
selection and failure propagation; fresh native data allocation; LFS preparation
and fixture custody; compiler/toolchain setup; and complete, candidate-bound
execution evidence. Collector regressions still reject incomplete compiler
streams, changed current executable/source bytes and false completion. They are
useful even though actual collection remains manual. Keep these cheap checks in
the local aggregate rather than adding a second scheduling mechanism; remove
identical duplicate assertions without dropping their failure cases. Release
controller tests and their invocation coverage remain part of the existing
suite. The separate Apple harness retains its own
[controller selection](../../scripts/apple-qualification.mjs).

Maintainers changing a controller, shared helper or declared toolchain run the
routine suite and the affected explicit regressions described below. Operators
preparing manual collection or qualification run those regressions before
releasing the actual workload. Portable regressions do not authorize that
workload or replace its candidate-specific proof. The five Apple controller tests that launch real POSIX process
groups explicitly skip Windows; portable policy and mocked lifecycle checks still
run there. The existing Apple qualification harness retains those real lifecycle
tests on macOS; a POSIX controller test is not itself native Apple qualification.
Portable fixture tests do not prove native Windows or Apple
execution.

The maintainers of each linked controller own its regressions. The invocation
owners below retain these checks because they reject active failures, even when
the actual workload is manual. This is a responsibility map; the linked sources
own complete assertions and file lists.

| Controller responsibility | Reason retained | Invocation owner |
| --- | --- | --- |
| [Gate and selection policy](../../scripts/ci-policy.mjs), [native workspace](../../scripts/ci-native-workspace.mjs), [platform authorization](../../scripts/platform-qualification.mjs), [release evaluation](../../scripts/release-qualification.mjs) and [Windows setup/controls](../../scripts/windows-native-setup.mjs) | Reject unsafe omission, missing/failed results, wrong caller/candidate, reused data and invalid release proof | Both local aggregates and the ordinary workflow selector's explicit regression invocation |
| [LFS preparation](../../.github/actions/restore-lfs-cache/action.yml) and [fixture production/custody](../../scripts/unified-state-artifact.cjs) | Reject missing assets, LFS credential use outside the repository, and pointer-only or mismatched fixtures | Both local aggregates and the ordinary fixture producer's explicit regression invocation |
| [Current coverage validation](../../scripts/ci-coverage.mjs) | Reject incomplete target/feature/output evidence without historical membership pins | Both local aggregates, ordinary contract validation and the Apple harness |
| [Apple workload controller](../../scripts/apple-qualification.mjs) | Reject inconsistent toolchain/resource inputs, timeouts and lifecycle/cleanup failures | Both local aggregates and the Apple harness |
| [Shared libtest parsing](../../scripts/libtest-results.mjs), [Linux collector](../../scripts/collect-linux-portable.mjs), [collection authorization](../../.github/workflows/linux-portable-collection.yml) and [Windows comparison](../../scripts/windows-native-comparison.mjs) | Reject formatter incompatibility, incomplete compiler streams, changed current source/executable bytes and false collection completion | Both local aggregates; actual collection retains its explicit manual entrypoint |
| [Apple desktop/build/lane adapters](../../scripts/apple-lane-evidence.mjs) | Reject partial desktop proof and malformed or mismatched compiler/build/journey/lifecycle association | Existing explicit Apple regression command and Apple harness |

Keep the local aggregate and hosted invocations distinct: the
[root package scripts](../../package.json),
[ordinary workflow](../../.github/workflows/ci.yml) and
[Apple harness](../../scripts/apple-qualification.mjs) each own their execution
list. The associated local/manual commands remain in
[getting started](../getting-started.md#running-tests) and the
[Apple workload procedure](#apple-qualification-workload). No second controller
schedule or dependency-trigger framework is needed for this inexpensive suite.

---

## Apple qualification workload

The independent [Apple workflow](../../.github/workflows/apple-qualification.yml)
and [Windows desktop workflow](../../.github/workflows/windows-qualification.yml)
accept explicit owner manual dispatches. The manual-only
[RC coordinator](../../.github/workflows/release-qualification.yml) invokes both
with clean Apple/Windows release-profile qualification and Linux portable
Core/CLI/headless Release proof. Ordinary CI does not invoke these
heavy workloads and Code Gate does not assess them. Necessary focused native
checks remain ordinary obligations; omission never claims native success.
There are no automatic PR, push or scheduled heavy entrypoints.

The accepted Apple workload and diagnostics remain intact. Successful
[run 41079344869](https://github.com/ryumiel/kiki/actions/runs/41079344869)
qualifies its original no-wrapper debug/unsigned inputs only. Earlier failures
remain failures. Neither that run nor portable controller tests establish
release-profile, signing, distribution, device or changed-feature proof.

Each attempt requires fresh owner usage/cost review and an explicit release;
included usage is shared and not reserved, standard overage may apply, and
billing settings remain unchanged. Reruns are refused. Authorizers run on Linux
before native allocation; Apple is bounded to one 90-minute macOS job and
Windows to one 120-minute native job and Linux Release to one 40-minute job.
Include all selected jobs in each cost review. The separate ordinary hosted
Windows Rust job retains its 50-minute bound and all not-yet-replaced
checks; these entrypoints provide no native execution or runner
retirement approval.

Before independent dispatch, bind `APPLE_QUALIFICATION_HEAD` or
`WINDOWS_QUALIFICATION_HEAD` to the resolved commit SHA and the corresponding
`*_QUALIFICATION_RESOURCE_EVIDENCE` variable to the dated reviewed snapshot.
RC uses `QUALIFICATION_HEAD` and `QUALIFICATION_RESOURCE_EVIDENCE` for both
platforms. Include the full SHA in the dated evidence and pass the identical
snapshot as `resource_evidence` with `cost_reviewed` enabled.

Dispatch the workflow from `main`. Set `target` to a full commit SHA or a Git tag
that points to a commit in the dispatch revision's history. The Linux
authorizer checks the event, owner, ref and first attempt before checkout. It
loads the controller from the dispatch revision, resolves the target once,
checks its ancestry and reads toolchain pins from the qualified commit.
The RC coordinator sends the resolved `qualified_commit_sha` to its reusable
workers. Each worker checks out that SHA even if the tag subsequently moves.
Version 2 requests and receipts identify the qualified commit. Historical
version 1 reports retain their original base, source and checkout identities.

RC consumes only same-run/attempt
proof with candidate, workload, target/toolchain and profile bindings, validates
required diagnostic digests, and directly requires both platform results.
Missing uploads, incomplete/failed/cancelled/skipped work, stale or mismatched
proof fail qualification. No previous or latest-success lookup supplies proof.
Diagnostics upload on failure; runner loss can still leave missing evidence,
which prevents qualification. Native work receives no provider credentials. The Windows worker uses the pinned
checkout to fetch LFS inputs and recursive submodules during authenticated
preparation, with credential persistence disabled before candidate setup and
execution.


RC release builds use a new target allocation and the unchanged release profile,
with compiler wrappers disabled for the clean baseline. Compiler messages must
identify actual optimized products whose files exist under that allocation.
Selected product files and the macOS app are retained with reports; temporary
compiler/cache trees are excluded from diagnostic uploads. No profile or symbol
stripping is introduced; profile tuning stays with #88. macOS uses its existing
normal native lifecycle and packaged app shutdown driver. Windows runs normal
native CLI/headless/desktop health and per-attempt authenticated state checks
inside owned Job Objects, then terminates only those Jobs and verifies zero
active processes; this claims bounded cleanup, not graceful Windows exit.
Linux Release builds select explicit x86_64 portable Core/CLI/headless packages
with no default native features, then reuse the POSIX native-smoke function for
actual normal authenticated CLI/headless startup, exit and owned cleanup. No
Linux Tauri application or native audio/gamepad/Vosk claim follows.
VR libraries and OpenXR Release layer/reader builds are separate products.
OpenXR's fetched SDK source SHA is recorded; its main branch is not called
pinned. iOS release evidence is unsigned app/library-test compile/link only.
Release reports cannot reuse dev E2E or earlier debug receipts.

Both macOS qualification builds use `npm run --prefix desktop bundle:macos`.
Each checks the executable `Contents/MacOS/kiki-rio` in its own built
`Kiki.app`, verifies the qualifying architecture, and starts the packaged
binary in deterministic isolated mode on an ephemeral loopback port. The
workload requires readiness and a clean shutdown. The smoke diagnostics
retain the Go build version read from the packaged executable.

The workflow selects an installed Xcode 26 toolchain and provisions the declared
Rust targets and existing native build tools. On the ephemeral hosted runner it
also switches the system developer directory to that Xcode, retaining the
`DEVELOPER_DIR` override. Tauri's archive subprocess replaces its environment
without that override, so both selections must agree. Before native work,
preflight compares developer directories, Xcode identities, Swift compiler paths
and Simulator SDK paths/versions with and without `DEVELOPER_DIR`/`SDKROOT`.
Missing, malformed or differing identities fail qualification; the bounded
probe logs are retained. These probes establish selection consistency, not the
SDK path used by a later nested Swift invocation.
It restores no target/compiler
cache and uses no compiler wrapper. The shared Node action may reuse npm registry
downloads. The workload preflights the actual host architecture, selected Xcode,
Simulator SDK and available iOS 26+ runtime; it never boots the Simulator.

The [workload command](../../scripts/apple-qualification.mjs) accepts `preflight`
or `run` followed by a new diagnostic directory. For example, from a clean
qualification checkout with dependencies and LFS inputs installed:

```bash
# APPLE_EXPECTED_CHECKOUT comes from the verified caller's tested checkout.
node scripts/apple-qualification.mjs run "$RUNNER_TEMP/apple-qualification"
```

The command records checkout and runner/image identities, exact tool versions,
resolved target feature trees, profile, cache state, commands and timings. Each
command has a deadline and owned process-group cleanup. Failures retain their
logs and fail the workload. A separately released new run preserves earlier
failed evidence; reruns cannot allocate Apple execution. Diagnostics are retained
for three days, so the owner retains needed evidence before remote expiry.
Before harness execution,
`node scripts/apple-qualification.mjs harness <new-absolute-output-directory>`
exclusively allocates that artifact root. Its `harness/` directory retains test
stdout/stderr, the outcome report and fixture diagnostics even if tests fail
before native qualification starts. A failed harness fails the job; the native
workload only starts after success and exclusively allocates the sibling
`workload/` directory. Existing roots are rejected rather than overwritten.

macOS execution builds the desktop **binary** test harness, discovers it through
Cargo JSON, records its exact test inventory and compares every outcome. Missing
native families, missing outcomes and newly ignored tests fail. The existing
test command disables the selected desktop package's defaults; transitive runtime
defaults still compile audio-hardware/gamepad/Vosk behavior in the qualified
configuration. Matching compiler and feature-tree records own that distinction;
`--no-default-features` is not a global native-feature exclusion. The existing
offline peer driver remains ignored in ordinary harness execution and runs under
the local and protected Go Rio voice journeys. The separate live cloud/physical CPAL driver
is an explicit offline exclusion, revisited with physical qualification. This
discovery and outcomes are checked against the independently listed current
executable, not an archived test-name array. The adapter derives configuration
from the actual Cargo invocation, locked target metadata and compiler records;
the verified CI caller supplies the independent tested-checkout SHA. Missing
current outcomes, changed required features and unowned ignores fail the shared
guard. Historical source-byte changes alone do not reject a candidate.
Its desktop-test result explicitly retains `laneQualified:false`. The full
aggregate also requires the product lifecycles, both external journeys and
separate iOS compile/link receipts; their existing workload assertions remain
mandatory.

Native application evidence separately builds the macOS app, CLI and headless
binaries. The [lifecycle smoke](../../scripts/apple-native-smoke.mjs) allocates
private retained data and ephemeral loopback Core ports, checks `/health` and
per-attempt authenticated state access, then
requires normal exit and absence of the owned process group. Only a proven
absent group passes cleanup; a denied or otherwise unknown probe fails. Smoke
records retain operation and cleanup failures separately, finalize completion
and last known exit, and detach owned observers on failure. Diagnostic write
failures are exposed alongside earlier errors. The macOS app uses
the [AppKit termination driver](../../scripts/apple-app-terminate.swift) bound to
its PID and packaged executable identity, exercising normal Tauri exit handling.
This is application bootstrap/cleanup evidence, not UI scenario or physical
audio qualification. Existing fixed DCS/VAICOM UDP listeners remain confined to
the fresh runner; no DCS or provider peer is supplied.

Compilation acquisition retains original stdout/stderr and a separate capture
file with the actual invocation, enclosing checkout, Rust host and Cargo compiler
messages, including dependency records. The [capture helper](../../scripts/apple-build-evidence.cjs)
strictly parses required Cargo records as complete JSON lines. It excludes
explicit compiler-message diagnostics using string, escape and nesting framing,
including physical splits inside diagnostic strings, and narrowly recognizes
unquoted Xcode destination rows. Neither exclusion supplies compiler credit.
Incomplete or mismatched diagnostic frames, new brace-leading continuation
lines, trailing content and Cargo records after build-finished fail capture.
Missing, failed, malformed or multiple build contexts also fail. Raw streams
remain unchanged; only validated output receives an exclusive capture file.
Existing journey builds retain their current JSON output per transport and
selected executable; no additional build is introduced. The parent collects
actual phase names only
after the full journey command and cleanup succeed. Expected membership remains
with the shared manifest. Lifecycle output reuses the existing smoke records.

The iOS app command forwards `--locked --message-format=json` and uses Tauri's
`-vv` option to avoid the pinned cargo-mobile2 archive path's `-quiet` output.
The retained run 41056109577 attempt 1 failed during iOS app capture: a split
diagnostic and unquoted Xcode destinations exposed the acquisition framing
assumption. The original app receipt remains absent; the full aggregate and
final tracked-input check were not reached. Parser replay of retained streams
verifies acquisition only and does not change that failed, incomplete result.
Native qualification remains pending separately released execution evidence.
Missing or prefixed required output fails capture; library-test records cannot
substitute for the app. These acquisition records alone do not grant full Apple
qualification. The producer must receive
`laneQualified:true` from the shared full aggregate, then pass the final tracked
input check before setting `completed:true`. Current native capture and provider
qualification still require separately released execution evidence.

Unsigned Simulator app and library-test compilation/linking are separate steps.
Direct Cargo commands use `--locked`; dependencies for both target triples are
prefetched with the lock, and subsequent Cargo work is offline. Tauri's macOS
and iOS builds also forward `--locked`. The final tracked-input check rejects generated
contract, scaffolding or lock drift. Simulator test execution, native audio,
signing, physical-device behavior and release packaging remain separate proof.
The retained workload/report is the no-wrapper baseline input for #392, not a
cache-backend recommendation or performance claim.

Use `node --test scripts/apple-qualification.test.mjs` for activation/head custody,
host/SDK/runtime, selected-versus-system toolchain consistency,
missing-suite/outcome, failed/ignored-test, timeout and cleanup regression checks.
These portable controller tests do not establish native execution. Inspect the
actual native run before any promotion. Code Gate failure/skip propagation needs
representative call-graph qualification. The producer normalizes current build,
journey and lifecycle results for the shared aggregate; desktop validation alone
cannot grant full-lane qualification. Run
`node --test scripts/apple-coverage.test.mjs scripts/apple-build-evidence.test.mjs scripts/apple-lane-evidence.test.mjs scripts/ci-coverage.test.mjs`
for current discovery/outcomes, actual configuration, result association and
cleanup regressions. Historical or synthetic fixture acceptance supplies no current
native execution credit.

---

## Platform migration contract

The accepted [platform ownership and merge-gate decision](../adr/ci-platform-ownership-and-merge-gates.md)
owns target lane coverage, manifest validation, fixture provenance, gate selection,
Windows retirement and native promotion. These are migration obligations; the
workflow descriptions below remain the current implementation. Independent
audits and stable gates implement #384; the linked delivery issues own platform
redistribution and fixture-provenance evidence.

| Delivery owner | Contract realization and evidence |
| --- | --- |
| [#384](https://github.com/ryumiel/kiki/issues/384) | Independent audits, stable Code Gate/Documentation Gate, selection negative tests and required-check migration or verified manual enforcement |
| [#385](https://github.com/ryumiel/kiki/issues/385) | Explicit Linux packages/features, executable coverage guard, independent current-run fixture and prebuilt Rio peer; qualified no-wrapper baseline |
| [#386](https://github.com/ryumiel/kiki/issues/386) | Windows native tests/builds/smokes and accepted same-revision coverage comparison before removing broad Windows execution |
| [#387](https://github.com/ryumiel/kiki/issues/387) | Hosted ARM64 Apple cost-aware bounded execution, actual explicitly requested native qualification |
| [#390](https://github.com/ryumiel/kiki/issues/390) | Browser/native scenario ownership and equivalence; required promotion remains conditional on #384 |
| [#391](https://github.com/ryumiel/kiki/issues/391) | Ordinary gate organization and independent manual/RC orchestration with candidate-bound failure handling |
| [#428](https://github.com/ryumiel/kiki/issues/428) | Deferred hosted Windows desktop E2E, negative controls, cleanup qualification and final self-hosted retirement |
| [#429](https://github.com/ryumiel/kiki/issues/429) | Deferred clean Release artifact builds and actual offline startup/cleanup proof for an explicitly selected candidate |

Coverage and workload acceptance remain with #385/#386/#387; their unfinished
execution does not block #391 infrastructure closeout. Actual qualification
under #428/#429 still requires the applicable accepted workload commands and
candidate-bound evidence. #386 retains each Windows CI responsibility until its
specific replacement is accepted. The ordinary portable cohorts use the
required Linux and retained Windows checks on the same candidate; captured
compatibility collection under [#427](https://github.com/ryumiel/kiki/issues/427)
is separate from that ordinary activation. Full local Windows validation remains
unchanged.

Recheck live issues and their native dependencies before execution. Cache
measurements from #392 are not prerequisites for those coverage deliveries.

### Coverage evidence validation

The [active coverage policy](../../scripts/ci-lanes.json) contains Apple product,
build, package-feature, linked-output, journey and lifecycle requirements.
[The validator](../../scripts/ci-coverage.mjs) checks these requirements and
current execution evidence. Run `node scripts/ci-coverage.mjs policy` and
`node --test scripts/ci-coverage.test.mjs` for policy and current-run rejection
checks. The manifest no longer contains archived test names/counts, imported
inventory provenance, selection hashes or exhaustive source/feature ownership.

Apple desktop coverage uses the current compiler-emitted executable's independent
listing and complete outcomes. The shared boundary checks native families and
explicit ignored-test ownership as well as current target/features/checkout.
The historical 223-test receipt, one-test supplement and whole-source pin are no
longer production expectations. Synthetic adapter inputs are test data, never
current native execution evidence. Changes to source tests require code review;
no archived list automatically rejects a removed test.

Full Apple qualification still requires all primary builds, both complete local and protected
journeys with their distinct desktop-worker and headless-simulation build
receipts, and packaged app/CLI/headless lifecycles. Partial desktop validation and
individual build results keep `laneQualified:false`. Missing roles, failed
compiler/configuration proof, incomplete outcomes or failed cleanup reject full
qualification. macOS app and journey builds remain separate from default
CLI/headless compilation. Required package features and actual linked outputs
remain explicit, without a frozen list of every compiler context.

Tauri's injected dependency feature is checked through locked full dependency
metadata and actual compiler output. The query filters both Apple targets with
repeated `--filter-platform`; its reachability graph cannot substitute for actual
compiler proof. iOS library-test and unsigned app evidence proves compile/link
only. Keep current compiler receipts and authenticated health, normal exit and
owned cleanup; `health.ready:false` remains valid without external peers. No local
controller test grants native qualification, runner availability or gate promotion.

### Portable Linux preparation tools

[`scripts/libtest-results.mjs`](../../scripts/libtest-results.mjs) owns shared
listing arguments, completed inventory parsing and complete outcome parsing.
Ordinary Linux coverage, Windows native comparison and the manual collector use
it directly. It rejects duplicate, missing, unknown or failed outcomes and
inconsistent completion counts. Callers enforce their own ignore policies.
`npm run test:qualification` exercises the helper and consumers.

Ordinary Linux first compiles its existing four-package normal-default selection
without running it, then lists each emitted binary independently. The subsequent
unchanged Cargo test invocation runs tests and doctests. Validation compares its
current compiler target set with locked metadata, checks the same executable
bytes against the pre-execution discovery and requires complete nonempty,
unfiltered, nonignored outcomes. Build/list/execution failure propagates through
pipefail and Code Gate. The build log, current-job discovery and execution log
are diagnostics, not a checked-in inventory or cross-job qualification receipt.

`node scripts/collect-linux-portable.mjs` remains a manual collection command on
actual Linux x86_64 from a clean committed checkout. It retains explicit portable
package/feature selection, compiler-emitted harness discovery, actual listing and
execution, doctests, standalone platform/bootstrap source tests and normal
CLI/headless lifecycles. Each command has a bounded
deadline and owned process-group cleanup; wrappers remain unset and compilation
uses a fresh target with dependency-cache observations reported separately.
Direct libtest launches use Cargo's package working directory so tests can
resolve the current checkout's fixtures.

The primary portable selection disables selected-package defaults but retains
DCS dependency defaults/scenario-yaml and explicitly enables tools scenario-yaml.
All actual compiler contexts enforce those capabilities and reject hardware,
gamepad and Vosk leakage. A separate no-default tools build executes the exact
YAML-disabled loader assertion, with its own compiler, target and binary proof.
Those named assertions are live requirements, not exhaustive historical test
inventories.

Current metadata and actual listings replace the fixed target/context/suite/member
counts and imported-state admission projections. New current tests run without
manifest edits. Every current declared harness must be present; empty listings
receive compile-only diagnostics, never execution credit. Required standalone
source suites must be nonempty. Collector intake verifies raw listings/outcomes,
compiler identity, source/harness bytes against the current checkout and binary
hashes before/after execution. These current-run hashes remain; they do not freeze
source to an earlier migration revision.

The standalone platform tests and filesystem-read bootstrap helper retain their
narrow assertions. They do not qualify a full Linux Tauri application or prove
BootstrapState parsing/projection/persistence. Actual tray/window/focus/D-Bus
effects remain outside portable qualification. Historical whole-file/line-region
pins and cfg-owner accounting are retired; code review owns source-removal and
excluded-file scope review, with no replacement automatic alarm claimed.

Reports under `target/ci/linux-portable-*/` always retain `laneQualified:false`.
Current collection does not establish native/RC success or exact captured-VAICOM
compatibility without the existing private baseline. The optional captured
regression and its honest unavailable-baseline limitation remain. Development
lifecycles do not establish Release qualification; the separate Linux Release
controller retains clean release builds, actual artifact smokes and its existing
candidate/run-bound evidence.

The required contract-validation job runs the active policy validator and its
current-run negative regressions before code generation. A failed selected job
fails Code Gate. The retired global ownership ledger no longer blocks ordinary
or release validation solely because historical source/membership changed.

The separate [Linux collection workflow](../../.github/workflows/linux-portable-collection.yml)
accepts only an explicit owner dispatch on its first attempt. Supply the existing
`base_sha`, `source_head`, `checkout_sha` and optional `pull_request` identity
inputs. Its five-minute source check verifies the current default-branch
candidate or the bound open PR test merge, including matching workflow and
authorization source. It loads the toolchain manifest and existing context
validator from the dispatch commit before executing candidate scripts, then
emits only the verified checkout SHA. Resource, cost,
storage and bootstrap execution release remains an operator/coordinator decision
before dispatch; source authorization does not encode or grant that release.

The collection worker uses Ubuntu 24.04 x86_64 with a 45-minute ceiling and
three-day artifact retention. It reuses the existing collector, declared setup
actions and lifecycle owners with compiler wrappers unset. The run/attempt-bound
`linux-portable-collection` artifact retains collection reports and raw diagnostics.
Missing or incomplete output fails collection, and a complete report must still
have `laneQualified:false`. Bootstrap results cover only the filesystem-read
helper; full BootstrapState tests remain desktop-owned. The carrier has no
ordinary Code Gate role or RC receipt. Collection does not establish native/RC qualification or unverified exact
captured compatibility.

`node scripts/unified-state-artifact.cjs produce` is the independent Linux
serialization producer helper. It requires repository/run/attempt context plus
`KIKI_FIXTURE_EXPECTED_CHECKOUT` from the independently selected checkout and
runs the exact API fixture test with no default features. The helper checks its
successful named-test outcome and writes the payload's provenance alongside it.
`verify` and Rio artifact mode validate the fixed producer configuration, current
schema identities and payload hash against independent consumer expectations.
They fail on missing or mismatched input without regeneration. The dedicated
`unified-state-fixture` job first restores the existing LFS cache so canonical
binary contract fixtures are materialized before schema/semantic validation. Its
regression reproduces pointer rejection and exercises actual cache checkout with
committed binary objects; custody verification and the uploaded pair stay intact.
Consumers download its
immutable artifact ID and independently check its run/attempt name, configuration,
checkout, schema identities and payload digest before testing.

### Current enforcement and resource observations

The active `Require Kiki merge gates` ruleset requires `Code Gate` and
`Documentation Gate` from GitHub Actions on `main`. The rule has no bypass
actors and permits a PR branch to fall behind `main`. When the base advances,
the merge owner reassesses selected checks under the
[per-check evidence procedure](../../WORKFLOW.md#assessing-evidence-after-a-base-advance).
The merge owner also verifies independent review and discussion disposition.

Verification uses `gh api repos/ryumiel/kiki/branches/main/protection`,
`gh api repos/ryumiel/kiki/rules/branches/main`, and each applicable ruleset's
detail, then authorized Settings inspection if availability or bypass behavior
is uncertain. Record access errors separately from absence. Follow the
[merge procedure](../../WORKFLOW.md#verifying-a-merge) for each candidate.

This public repository uses hosted runners for ordinary Windows jobs.
Check current Apple capacity and included allowance before qualification. The ADR fixes the standard hosted
ARM64 choice and bounded cost-review boundary. #387 must check fresh included
usage, flag likely overage and verify compatible Xcode/SDK/runtime evidence
before an explicitly released attempt. No billing setting,
runner registration, required-check setting or trust isolation is changed here.

---

### Browser and native desktop qualification

The [browser workflow](../../.github/workflows/desktop-browser.yml) runs a
bounded advisory presentation subset on GitHub-hosted Ubuntu 24.04 x64. The
explicit runner label keeps the image within the locked Playwright version's
supported platforms. Playwright's `chromium` channel launches full Chromium,
so installation uses `--no-shell` to omit the separate Headless Shell download.
The workflow retains Chromium installation output in
`test-results/setup/chromium-install.log` inside the Desktop workspace, outside
the output directories Playwright clears before running tests. Use this log
to diagnose setup failures and `test-results/browser-run.log` for scenario
execution. The
[browser configuration](../../desktop/e2e/browser.config.ts) selects the same
scenario files as native qualification, supplies an explicit disconnected command
fixture, owns Vite and fresh browser contexts, and rejects ambient endpoint
reuse. The [inventory guard](../../scripts/check-desktop-e2e-inventory.mjs)
compares every native-discovered scenario with its accountable fixture/platform
owner and advisory follow-up in the
[scenario inventory](../../desktop/e2e/scenarios.json). Ordinary PR/push runs
execute each selected scenario once. Manual workflow dispatch additionally runs
the positive, unknown-command, teardown and occupied-endpoint
[qualification controls](../../scripts/qualify-desktop-browser.mjs) after the
suite succeeds. Use manual qualification when changing the browser fixture,
failure injection, endpoint lifecycle or qualification runner. Both routes
remain advisory and retain diagnostics; ordinary runs do not repeat deliberate
harness qualification.

Keep browser execution unconditional on ordinary PRs and pushes. A changed-path
selector would need to account for shared contracts, fixture/setup code and
frontend dependencies as well as scenario files; no measured runtime benefit
justifies that extra selection and failure-handling machinery. The existing
single scenario pass is the bounded choice. Browser gate promotion and job
consolidation remain optional separate changes, with no completion dependency
on either. Native desktop evidence (#428), actual release execution (#429) and
release redesign (#463) remain separate obligations; this choice supplies none
of their missing proof.

The independent Windows qualification entrypoint retains the native scenario
selection. Requested qualification requires its successful result. Its [native configuration](../../desktop/e2e/playwright.config.ts)
and [setup](../../desktop/e2e/global-setup.ts) retain process-identity tracking,
refuse ambient CDP/data reuse and fail on uncertain cleanup. Native setup
reserves run-specific frontend/CDP/HMR endpoints and verifies their owned
process identities before network interaction. An IPC-gated separate-console
launcher establishes root ownership before application child startup. Ordinary
development retains its frontend port, while fixed application endpoints
still require serialized qualification. Native setup can exclusively create a
fresh path selected by the existing `KIKI_DATA_DIR` setting; its default remains
checkout-local. The CI workspace helper separately preserves existing
checkout-local data while allocating the selected job data outside the checkout.
The
[desktop testing guidance](../../desktop/README.md#testing) owns invocation and
failure/interruption proof, including coexistence with an unrelated development
server. Native persistence,
PTT, VR health, shell/process behavior and Tauri CSP are distinct obligations;
browser fixtures cannot satisfy them. The
[desktop testing guide](../../desktop/README.md#testing) owns invocation and
lifecycle details. Both lanes retain per-attempt diagnostics, with automatic
retries disabled so a later successful attempt cannot erase a failing result.
Both jobs upload diagnostics on every outcome, including startup failures
before a trace can exist. The Windows
[controls adapter](../../scripts/windows-hosted-controls.mjs) runs direct existing
harness entrypoints: one default native dependency prebuild, Windows process and
listener integration regressions,
occupied-CDP refusal, startup/assertion/teardown negatives and a final full
positive suite with an unrelated development-port sentinel. Earlier case outputs
are archived before the positive report is consumed. Candidate proof requires
the exact six-case sequence, intended outcomes, cleanup, prebuild identity and
nonempty diagnostics. The existing scenario ownership/discovery guard runs
before controls, and the final positive count must match its fixed tracked
inventory. This is portable controller structure until actually run
on hosted Windows; it is not native proof by itself.

The prebuild records actual checkout, command, tool versions, profile/features,
product paths and time in the checkout-owned target. Tauri dev still embeds its
per-run configuration and adjusts default feature labels, so this prepares
dependencies without claiming an identical final harness binary or speed gain.
The wrapper adds no outer Job/console topology. Historical actual console
interruption controls remain source-bound under the
[desktop evidence guidance](../../desktop/README.md#testing); actual hosted
console Ctrl+C is explicitly unproven.

Required cache/disk observation files accompany the receipt. Degraded cache
statistics and unknown disk observations are truthful states, not correctness
failures or invented hits/capacity. Observation-file writes and required uploads
still fail if missing; actual compiler/test/ownership failures remain failures.
Ordinary Windows cache statistics use the same
[observation helper](../../scripts/windows-hosted-observations.mjs).

No E2E scenario is promoted to required status by this split. Promotion still
uses the accepted ADR and implemented #384 gate; no unconditional dependency
on #384 is introduced. Actual Linux equivalence and Windows startup/cleanup
execution remain acceptance evidence, separate from local fixture simulations.

## Job Topology

```text
select (Ubuntu, 5 min) → all selected correctness jobs
hydrate-lfs (Ubuntu, 10 min; needs select) → LFS consumers below
linux-rust (Ubuntu, 20 min; needs select + hydrate-lfs)
rust (TORRENTNANO or GitHub-hosted Windows, 50 min; needs select + hydrate-lfs)
desktop-tests (Ubuntu, 10 min; needs select)

unified-state-fixture (Ubuntu, 15 min; needs select + hydrate-lfs)
  ├── typescript-tests (Ubuntu, 15 min)
  └── contract-validation (Ubuntu, 15 min)

style (Ubuntu, 10 min)
desktop-ipc-boundary (Ubuntu, 5 min)
Code Gate (Ubuntu, 5 min; direct needs: select + all ordinary correctness jobs)

Independent explicit manual qualification:
  Apple → Ubuntu authorization → macOS ARM64 native workload
  Windows → Ubuntu authorization → hosted Windows desktop E2E
Manual RC → both heavy platforms + Linux portable Release → Release Qualification
Manual Linux collection: Ubuntu source authorization (5 min) and collection-only worker (45 min)
```

- Selected central hydration is the sole ordinary object-cache publisher. Its
  required result and each consumer preparation fail closed; an unselected skip
  is valid only without selected LFS consumers. Workers retain native pull
  fallback if the cache is unavailable or incomplete.
- `linux-rust` runs the [ordinary portable cohort](../../scripts/ci-coverage.mjs)
  (`kiki-api`, `kiki-dcs`, `kiki-test-util` and `kiki-core`) with normal default
  features and Cargo's integration, doctest and example selection. Native Cargo
  JSON supplies compiler targets/features; independent current executable discovery
  and libtest parsers reject missing, empty, filtered, ignored or
  failing replacement targets and missing doctests. No new qualification receipt,
  collector or manual comparison carrier is required. Build/list/execution diagnostics are retained.
- `rust` retains full workspace/all-target Clippy and the selected workspace
  packages' default/native tests. Core runs separately with the full normal-default
  `cargo test --locked -p kiki-core --verbose` selection, including doctests.
  Running the complete suite covers Windows path, token-file and future core
  behavior without maintaining namespace filters or a separate namespace
  inventory validator. Linux retains its full core coverage. Cargo's exit
  status fails the Windows step directly. The job also retains OpenXR smoke and failure
  propagation, CLI/headless builds and ts-rs drift checks. The Windows IPC smoke
  test runs `kiki-headless` with a dedicated [Node WebSocket peer](../../scripts/ipc-smoke-peer.cjs).
  The separate [Kiki Rio v3 workflow](../../.github/workflows/kiki-rio.yml)
  builds and tests the Go Rio service.
  Windows CI builds all three Desktop executables in a dedicated package-only
  Cargo step. This step catches missing feature declarations that the workspace's
  unified graph can mask. The next step checks role selection using those same
  executables. The workspace test command still runs the Desktop unit harness.
  `validate:tsrs` then checks binding drift from the type-only crate in the shared
  Cargo output directory. The Linux contract lane
  independently stages and checks the four JSON-generated artifacts without
  desktop compilation. See the [generation guide](../arch/contracts.md) for
  explicit publication commands and ownership discovery.
  The package exclusions apply **only to Windows CI**. See the
  [local testing guide](../getting-started.md#running-tests) for workspace tests
  and the [Desktop guide](../../crates/kiki-desktop/src/README.md#native-test-diagnostics)
  for the standalone Windows role check.
- Linux Rust tests materialize binary LFS fixtures and the pinned DCS-BIOS
  submodule before ending source credentials. An API unit test can generate a
  fixture in its isolated checkout; it neither publishes that output nor
  replaces the independent producer/artifact custody below.
- `unified-state-fixture` runs the portable serialization producer independently
  of Windows. Its artifact binds the current run, attempt, checkout, schemas and
  fixed no-default-features configuration.
- `typescript-tests` and `contract-validation` require that producer, download by
  immutable artifact ID, and verify provenance before artifact-mode consumption.
  Missing or mismatched evidence fails without regeneration. TypeScript tests
  prepare a matching no-default-features Core peer before Vitest workers start.
  Code Gate directly requires the producer whenever either consumer is selected.
- Native desktop E2E is outside this ordinary job graph. Its independent
  qualification has no `rust` prerequisite and fails when requested work fails.
- `desktop-tests` runs unit tests and the frontend production build. The build
  runs TypeScript checking before Vite bundling (`tsc && vite build`), so a type
  error fails the build and job without a separate typecheck step. Unit tests
  and the build run even if an earlier check fails, unless cancelled; each can
  fail the job. The build uses
  `npm --prefix desktop run build` locally and does not package the native app.
- `contract-validation` retains ownership of root codegen regression tests,
  generated-contract drift, and schema validation. Like `npm run validate:local`,
  it runs `npm run test:intent-contracts` before checking the repository's intent
  catalogs for drift. The frontend job does not repeat these checks.
- `style`, `desktop-tests` and `desktop-ipc-boundary` are independent and do not
  restore LFS. Desktop diagnostic continuation requires successful credential
  cleanup even after a later check fails.

---

## Selection, stable results and audits

[`scripts/ci-policy.mjs`](../../scripts/ci-policy.mjs) owns the bounded selector
and result evaluator. The selection job fetches complete history and supplies the
explicit PR base SHA or push-before SHA and the tested checkout SHA. Git diff
uses NUL-delimited paths with rename detection disabled, so both the deleted
old path and added new path participate. Enumeration is limited to 10,000 paths
and 2 MiB; missing/zero/unavailable base, empty or truncated output, command
failure and exceeded bounds fail selection. They never mean documentation-only.

Schema version 3 records revisions, path count and explicit booleans/reasons for
every known correctness job and audit surface. The
[selector source](../../scripts/ci-policy.mjs) defines accepted input classes.
Conservative selection retains correctness/native coverage when inputs are
shared or uncertain. Broad Windows execution remains selected for those inputs
until the coverage migration is accepted.

A narrow exception covers changes limited to these existing desktop stylesheets
(optionally with documentation-only inputs): `desktop/src/App.css`,
`desktop/src/components/ClientView.css`,
`desktop/src/components/ErrorBoundary.css`,
`desktop/src/components/StateViewerModal.css`,
`desktop/src/components/intents/IntentTestingTab.css`,
`desktop/src/components/toast/Toast.css`, and `desktop/src/styles/overlay.css`.
Every affected stylesheet must be a regular tracked file in both compared Git
trees. Additions, deletions, unsupported rename/file-type cases, other CSS paths,
and mixed executable/shared or unknown inputs retain conservative selection;
failed tree lookup fails selection. The allowlist does not expand automatically.

For this CSS-only case, Shared Style, Shared Desktop and Shared IPC Boundary
remain selected, along with the selector and Code Gate. Desktop TypeScript,
tests and the frontend production build still run. Unrelated Windows Rust,
Linux Fixture, Shared Rio and Shared Contract jobs are omitted, so Hydrate LFS
is unnecessary. No native/Rust test inventory is retired. The independent
Documentation Gate and advisory browser workflow are unchanged.
These stylesheets are desktop frontend inputs, not Rust/Rio/contract-generation
inputs. Tauri packages the built frontend through `frontendDist`; this selection
retains frontend build/browser checks but does not establish native packaging or
Windows execution for CSS-only changes. Browser results remain advisory and do
not establish native qualification. Measured CSS-only savings are not implied
by timings from runs that selected all jobs.

Owners adding required native jobs must extend the selector inventory, direct
Code Gate needs and negative tests together.

`Code Gate` runs with `always()` and directly needs the selector and the
[source-owned ordinary job inventory](../../scripts/ci-policy.mjs).
It reconstructs the source/base/tested-checkout
context and validates the exact selector schema and checkout
SHA, then requires success for selected jobs and an explicit skip for unselected
jobs. Missing/unknown/cancelled/failed results and selected skips fail. Fixture
upload and both independent artifact consumers remain required: a failed upload,
missing artifact or consumer validation fails their job and the gate. Full
producer provenance validation is the separate #385 obligation. Advisory E2E
is excluded from this aggregate. Both CI and docs workflows have no path filter.

[`audits.yml`](../../.github/workflows/audits.yml) is independent of correctness:
Cargo, root npm and desktop npm have independent results.
The [audit selector](../../scripts/ci-policy.mjs)
owns change-based selection. Monday 04:17 UTC schedules
and manual dispatch run all three. Each audit retains JSON findings, stderr,
exit code and tool versions for 14 days and links maintainer triage in its run
summary. Setup failure remains failing with a missing-evidence summary; findings
are never masked with continue-on-error. See the
[audit guideline](../guidelines/dependency-audit-guideline.md#8-independent-audit-reporting)
for owner, destination and cadence. These runs can be red while Code Gate passes.

Run `node --test scripts/ci-policy.test.mjs` for negative cases and real temporary
Git rename/deletion/base enumeration. Tests cover malformed output, failed or
cancelled prerequisites, missing results, unexpected skips, fixture-consumer
failure and audit/advisory isolation. `actionlint .github/workflows/ci.yml
.github/workflows/docs.yml .github/workflows/audits.yml` checks workflow wiring
when actionlint is installed. Local evaluator tests do not establish native
execution or a hosted failure experiment; inspect actual current-head check
runs and selected jobs before merge.

## Documentation Validation Workflow

[`.github/workflows/docs.yml`](../../.github/workflows/docs.yml) runs three
independent Ubuntu jobs on manual dispatch, on pushes to `main` and `master`,
and on every pull request. It has no path filter, so changes to every tracked
input class can reach the documentation validators; the workflow file remains
authoritative for the exact commands.

- `link-check` (shown as "Link Check") runs Lychee over Markdown files using
  [`lychee.toml`](../../lychee.toml), which lists specific references excluded
  after recurring upstream failures. It rescans each external HTTP(S) URL
  that returned 503 once. An accepted retry clears the original 503. Persistent
  503s and other link failures still fail the job and appear in its logs.
- `markdown-lint` (shown as "Markdown Lint") runs the tracked-Markdown lint.
- `validate-docs` (shown as "Validate Documentation") runs Mermaid validator unit tests
  (`npm run test:validate-mermaid`), Mermaid rendering, doc-port, and doc-path
  validators, each of which fails the job, then the
  documentation coverage fixtures and
  general documentation conformance check (`npm run check:docs:conformance`) as
  an advisory step. That command does not perform ADR conformance or
  before/after acceptance; decision-record review remains manual under AFDS
  §7.4 and the documentation checklist.

`Documentation Gate` directly needs all three hard jobs, runs with `always()` and
rejects any result other than success. Workflow permissions are read-only,
validator jobs have 10-minute bounds, the gate has a 5-minute bound, and obsolete
PR runs are cancelled per ref. Default-branch documentation runs are retained.

The advisory steps are non-blocking in both directions. They run whenever the job
was not cancelled, so its findings appear even after an earlier validator has
already failed the job, and its own result never changes the job's result. Its
findings are printed to the step log and are advisory, as described under
Advisory Conformance Checks in the
[documentation checklists](../guidelines/documentation-checklists.md). A failed
coverage-fixture assertion signals a validator regression, while a failed
conformance step signals that its script did not complete; neither result makes
the documentation fail a gate. Promoting one of its rules to a blocking check is
a separate change under
[AFDS §7.4](../guidelines/documentation-standard.md).

---

## Current Windows Build Strategy

### DCS/VAICOM test isolation

Ordinary Rust checks use test-owned loopback endpoints for VAICOM commands,
state and events. Rio IPC tests start owned Rust Core fixtures on retained
ephemeral TCP listeners instead of auto-detecting an installed Core. DCS and
VoiceAttack need not stop on the Windows runner,
and fixture suites do not serialize around installed simulator ports.
The [runtime test guide](../../crates/kiki-runtime/tests/README.md#parked-f-14b-taxi-command-bench)
links the explicit controlled port-occupancy qualification command. Run that
command on a host where it can own the sentinel ports; it fails on bind errors
or test traffic reaching those sentinels and runs independent suite copies
concurrently. These fixture results do not replace explicit live simulator
qualification. The workflow file continues to own the required CI commands.

### Why Rust validation stays in one job

Clippy, tests, the CLI build, OpenXR verification, and IPC verification all
need the Windows build environment or outputs from earlier Rust steps. Keeping
them in one job avoids transferring build artifacts between jobs and lets later
steps reuse the same local Cargo output.

Windows Clippy, workspace and full core tests, and the later CLI and
no-default headless builds use `target/shared` through step-scoped
`CARGO_TARGET_DIR` values. This reuses compatible dependency and native
build-script preparation; Cargo still distinguishes Clippy-specific units and
incompatible feature configurations. The isolated IPC smoke consumes
`target/shared/debug/kiki-headless.exe`. Linux Rust Checks retains the default
target directory and its existing portable test invocation. If an earlier
required step fails, later build and test steps are skipped; failure-reporting
steps with `always()` can still run.

### Ordinary validation timings

Run `node scripts/ci-timings.mjs RUN_ID` with an authenticated GitHub CLI to
read ordinary CI job and step timestamps. Job queue time uses job creation to
job start. The report identifies all direct Code Gate prerequisites tied for
last completion, the interval from that completion to gate start, and total
elapsed time from run creation to gate completion. Skipped jobs have no measured
execution time. After a partial rerun, jobs can come from different attempts
and total elapsed time still starts at the original run's creation.

Ordinary Cargo builds, tests and Clippy use `--timings`. The Windows setup,
Linux Rust, Linux fixture-build and Rio peer-build diagnostics retain Cargo
HTML reports and linker observation files. Use the existing Cargo logs for
compilation completion and per-harness time, and the existing sccache output
for hit and miss counts. The linker files record elapsed time and exit status
for the process that invokes `lld-link` on Windows or the complete `cc`
driver on Linux and macOS. Their start timestamps can be matched to an Actions
step. A ready observation with no invocation files means none were observed.
An unavailable observation or missing artifact provides no invocation evidence.
Custom absolute linker paths may bypass the default PATH observer. Ordinary CI
currently runs Windows and Linux. macOS qualification remains separate.

### Windows runner selection and diagnostics

Ordinary Windows Checks use the same commands and Code Gate result on both runners.
The public repository uses `windows-2022`. The TORRENTNANO route requires
a private upstream repository, an eligible main push or same-repository PR
and no hosted-only override. Explicit desktop qualification uses hosted Windows.

[Kiki Rio v3](../../.github/workflows/kiki-rio.yml) runs on matching pull
requests and pushes to `main`. Its Windows Go checks use the same TORRENTNANO
eligibility rules with `windows-latest` as the fallback. Eligible jobs verify
the runner service identity, use the PR head for same-repository pull requests,
and log fresh Go test results by test. Review the cold Windows credential read
and shared native fixture results in that job's output.

Hosted macOS uses the pinned Go setup action to restore and save only the Go
build and module cache directories. Both `kiki-rio/go.mod` and
`kiki-rio/go.sum` feed its cache key. Windows leaves Actions caching off and
uses Go's own directories. On every runner the ordinary tests run with
`-count=1`. On macOS the race tests also run with `-count=1`, so restored
compiled packages can speed up the job while the test binaries still run.

For an eligible private configuration with an offline runner, set
`KIKI_WINDOWS_HOSTED_ONLY=true` and requeue the work in a fresh run.
The selector controls scheduling. Restrict personal runner access through
repository and runner settings. Keep public contributions on hosted runners.
Review each external contribution's workflow changes before approving a run.
Check repository webhooks separately from Actions. A receiver that notifies a
local development agent must authenticate deliveries, bind them to a trusted
repository and revision, and pass only verified event metadata to the agent.
Keep issue and comment text outside the instruction channel. Disable a receiver
if its authorization or handling of external input cannot
be verified.

TORRENTNANO runs the Actions service as NETWORK SERVICE. Its runner tool cache
contains the checksum-pinned LLVM linker under `kiki-llvm/23.1.2/x64`. The
service needs PowerShell 7, rustup, MSVC Build Tools with CMake, the Windows
SDK and WebView2. Both routes clean the checkout and use the shared
[native setup action](../../.github/actions/setup-windows-native/action.yml).
Each service job starts with a fresh Cargo target and its own sccache daemon.
The compiler cache persists separately under the service account's
`%LOCALAPPDATA%/Kiki/sccache/kiki-windows-v1`, capped at 10 GiB. Only a push
whose checkout exactly matches the `main` event SHA can write to this cache.
Same-repository PR jobs read the same local cache in read-only mode. Native setup
starts the daemon after installing sccache and verifies its effective cache path
and mode before the Rust checks. CI collects statistics and stops the daemon at
the end of the job.

Windows Checks on TORRENTNANO use the service account's
`%LOCALAPPDATA%/Kiki/npm-cache` for npm downloads across jobs. The shared Node
setup action logs the effective npm cache path and skips the GitHub Actions npm
cache on this route. GitHub-hosted Windows Rust checks key the Actions npm
cache on the root `package-lock.json`. Both routes verify the declared Node
and npm versions and run `npm ci --omit=dev` at the repository root.

Native tests check window show/hide state on the service desktop. Interactive
presentation remains part of desktop qualification.

[#388](https://github.com/ryumiel/kiki/issues/388) tracks delivered ordinary
hosted setup and source credential
termination; [#431](https://github.com/ryumiel/kiki/issues/431) restores central
LFS hydration with native worker preparation. Actual hosted desktop E2E, negative controls, owned-process cleanup
qualification and final self-hosted retirement remain deferred under
[#428](https://github.com/ryumiel/kiki/issues/428). Local script tests do not
establish that acceptance or authorize teardown of an existing runner service.

[#386](https://github.com/ryumiel/kiki/issues/386) retains ownership of coverage
migration; all current Windows checks remain required until replacements are
accepted. Captured compatibility remains deferred under
[#427](https://github.com/ryumiel/kiki/issues/427), and clean Release artifact
qualification remains separately deferred under
[#429](https://github.com/ryumiel/kiki/issues/429).

Both workflows run declared Node and the private workspace helper before
installing dependencies. The helper preserves unknown `.kiki-dev` data and
allocates a new job-owned path outside the checkout and automatic runner-temp
cleanup. Rust exports its fresh data directory. The E2E workspace preflight exports and
checks an absent child before starting the controls adapter. The adapter then
allocates a separate fresh child for each case; native setup exclusively creates
that exact case-selected path and verifies its identity in the retained evidence. Existing files, directories, links, ambiguous isolation and unknown
ownership fail closed. The native harness removes only owned child data after
confirmed shutdown and retains it when shutdown is uncertain.

Setup verifies hosted architecture, declared Rust/MSVC, native assets, CMake,
CTest and the actual WebView2 runtime. GitHub-hosted Windows uses the remote
GitHub Actions compiler cache. It defaults to read-only and an ordinary `main`
push can write only when the checkout equals its event SHA. Cache
misses still compile and execute tests. Always-eligible steps retain setup and
validated sccache JSON alongside existing native diagnostics. Hosted VM disposal
removes local paths, so required evidence must be uploaded before disposal;
missing evidence cannot become qualification success. Neither setup nor cache
statistics prove native correctness or a speed benefit.

The [workspace tests](../../scripts/ci-native-workspace.test.mjs) exercise
sentinel preservation and allocation/refusal/forwarding. Actual hosted endpoint,
process, private-profile and unrelated-process preservation remain required
execution proof. No broad process-name or profile cleanup is introduced.

The reusable [Windows normal-smoke helper](../../scripts/windows-release-smoke.ps1)
accepts an explicit `-Executable` and a fresh `-Diagnostics` directory. It
starts that executable with owned private data, WebView profile and loopback
endpoints, checks normal-runtime health and token-authenticated state readiness,
then requires its Windows Job Object to reach zero active processes. The helper
is profile-agnostic: it neither builds Release products nor authorizes a run.
The explicit RC controller selects Release products for this helper. Job Object termination is not graceful
exit, frontend-rendering or physical-device proof; diagnostic data/profile files
are retained rather than claimed deleted. Source tests are not native execution
evidence.

### Why source mtime restoration is no longer used

The current compiler cache does not restore an old Cargo target tree, so no
source-mtime restoration step is introduced. Earlier target-cache timestamp
handling is historical context below; it does not establish performance of the
new hosted configuration.

### Why there is no remote Rust target cache

The first self-hosted version still downloaded the hosted Rust target cache.
The change recorded in [PR #34](https://github.com/ryumiel/kiki/pull/34) found
that restoring approximately 1.8 GB took 3m48s, or 63% of that measured Rust
job. Removing the transfer and retaining `target/` locally reduced the observed
warm Rust job from approximately 6 minutes to approximately 1m11s. These are
measurements from the cited transition runs, not a general benchmark for every
runner or revision.

The current hosted path uses the pinned sccache action and retains no remote
Cargo target archive. The historical measurements above do not justify a
performance claim for this new path. The separate LFS cache remains independent.

---

## Cache Strategy

### Hosted compiler cache

Ordinary Windows checks use the hosted image's MSVC-compatible `lld-link` for
Rust linking. Shared native setup preserves the workflow's linker selection;
explicit Windows qualification retains `link.exe`.

Local builds use the workspace dev profile's limited debug information.
The test profile inherits it. Windows Checks, Linux Rust Checks, Linux Fixture
and Shared Fixture Checks override both dev and test with `line-tables-only`
to retain source locations in backtraces. This includes the isolated Windows
CLI readiness build. For richer debugger information, see
[Running Tests](../getting-started.md#running-tests) for session overrides.

Windows native setup and the routine Linux cache action install sccache 0.23.0.
The four jobs above enable `SCCACHE_CACHE_PROC_MACROS=1`. The
[Rust cache key](https://github.com/mozilla/sccache/blob/v0.23.0/docs/Rust.md)
includes the linker binary for eligible procedural macros. The first `lld-link`
or `cc` on PATH is our timing observer, so its binary incorporates a digest of
the real driver and runner image version. On Windows the digest also includes
the MSVC and Windows SDK versions. The Windows observer alone omits its PDB
and uses a fixed PE timestamp for reproducible cache keys. If observer setup
fails, including a missing Linux image version, subsequent steps disable
proc-macro caching.
The key does not cover every system library. Refresh the cache namespace after
an in-place toolchain change that leaves those identifiers unchanged.
The opt-in does not cache Rust test executables. Explicit Windows qualification
retains its separate namespace, profile and linker settings.

Ordinary Linux Rust Checks (`linux-rust`) and Windows Checks (`rust`) set
`SCCACHE_MAX_FRAME_LENGTH=134217728` (128 MiB) before cache setup starts the
daemon. This accommodates large IPC messages and addresses reproduced local
transport failures. Release builds and explicit profile overrides keep their
own settings.

Profile changes and Windows' shared output path can change compiler-cache keys.
The initial read-only PR run may miss older entries; normal trusted-main
publication populates eligible new entries without changing cache trust.
Confirm Linux and Windows correctness through their ordinary hosted jobs and
observe timing/cache behavior as subsequent normal runs become available.
Local Windows timing does not predict hosted or Linux benefit.

Routine Linux `linux-rust` (Linux Rust Checks), `unified-state-fixture` (Linux Fixture)
and `typescript-tests` (Shared Fixture Checks)
use the [routine cache action](../../.github/actions/setup-rust-cache/action.yml)
before the portable tests, fixture generation and runtime peer build.
Compiler subprocesses inherit `RUSTC_WRAPPER=sccache`, `SCCACHE_GHA_ENABLED=true` and
`CARGO_INCREMENTAL=0`. The action uses the GHA backend
in namespace `kiki-routine-v1`. PR and off-main
runs are read-only; only a push to `main` whose actual checkout equals the event
SHA enables writes. Cache misses compile normally. Builds, tests, fresh fixture
production and provenance verification still execute; compiler/test failures
remain failures, and cache/service errors remain visible.

Independent [Audit Cargo](../../.github/workflows/audits.yml) verifies the
release attestation for cargo-binstall and uses it to install the official
RustSec Linux binary without source fallback or compiler cache traffic.
When updating cargo-audit, verify the release archive and pin the SHA-256
of the extracted executable. A failed verification stops setup before the audit.

The [Windows setup helper](../../scripts/windows-native-setup.mjs) retains its
existing pinned integration and strict main-write identity check. Style only
runs rustfmt, Shared Contract only queries Cargo metadata/features/downloads,
and other routine jobs do not compile Rust: they do not install this action.
Routine macOS Go service and race tests run in Kiki Rio v3. The Rust
compiler cache applies to routine Rust compilation. There is no routine
macOS Rust job. Apple qualification remains an explicit workflow.
Apple/manual/RC qualification and standalone Linux collection retain their
existing clean/no-wrapper policies. Cache setup does not select additional workloads, and Rust
sccache does not establish Swift/Xcode compilation caching.

Dependency downloads, LFS objects and compiler outputs are distinct caches.
No entire target directory, authoritative fixture/provenance, source credentials
or generated acceptance evidence is archived in the compiler cache. Consumers
continue to require the current run's exact fixture artifact.

Each newly enabled job logs `sccache --show-stats` even after a failed workload;
only this observation step is best effort. It exposes compile requests,
hits/misses and cache errors without converting a failed build/test into success.
The pinned action's annotation/post statistics are disabled, as on Windows.
Use ordinary CI job/step timestamps to include setup, observation and post-job
costs in complete job duration. Missing warm-cache evidence stays unknown;
there is no minimum-hit quota or separate benchmark prerequisite. Existing run
observations do not establish causal acceleration or billed savings.

Rollback removes the routine cache action from these four jobs and their
statistics steps, restoring their previous compiler environment. Preserve
Windows integration, fixture custody, job selection and all required tests.

### LFS cache

The object cache is independent of Rust build output. Selected central
`hydrate-lfs` and its four real consumers use the same selected commit and
[shared action](../../.github/actions/restore-lfs-cache/action.yml). Only central
hydration publishes the current `lfs-objects-v2-` object-only cache; each consumer
materializes through native checkout and retains pull fallback. Cache restore
and save are best effort; asset preparation is required. Native availability
metadata does not independently verify every cached byte. See
[LFS bandwidth optimization](lfs-bandwidth-optimization.md) for correctness
owners, credential lifetime, cache keys and failure handling.

### Historical hosted-runner strategy

Before the self-hosted transition, disposable Windows runners restored Rust
build output and Cargo dependencies from GitHub Actions cache. The final hosted
design used this key shape:

```text
{runner.os}-rust-target-v6-main-{rust-version}-{cargo-manifests}-{toolchain-config}
```

That design evolved as follows:

- `v3` bundled `~/.cargo/registry/index`, `~/.cargo/registry/src`, and
  `~/.cargo/git` with `target/` to keep dependency source timestamps aligned
  with Cargo fingerprints restored from another VM.
- `v4` restored source mtimes after checkout to prevent fresh checkout
  timestamps from invalidating restored workspace artifacts.
- `v5` consolidated three Windows jobs and removed `.pdb` files and downloaded
  `.crate` archives before saving.
- `v6` kept `target/clippy` and shared `target/dev` output in one cache so tests
  and the later CLI build could reuse work.

Only `main` saved that Rust cache, exact hits were not saved again, and a
`Windows-rust-target-v6-main-` prefix allowed fallback restores. The resulting
cache was approximately 1.7–2.5 GB after stripping in the measurements recorded
at the time. All of these details are historical; they do not describe the
current workflow.

---

## Security and Operational Guardrails

### Least-privilege permissions

```yaml
permissions:
  contents: read
```

The workflow needs read access to repository contents. Cache operations use the
Actions runtime token rather than the `GITHUB_TOKEN` contents permission.

### Concurrency control

```yaml
concurrency:
  group: ci-${{ github.ref }}
  cancel-in-progress: ${{ github.ref != 'refs/heads/main' }}
```

- Pull-request and non-`main` branch runs cancel stale runs for the same ref.
- `main` runs complete to preserve the full CI signal and allow LFS cache
  population to finish.

### Action version policy

All external Actions in the workflows and local composite actions use full
commit revisions. Comments retain the reviewed major family; updates require
reviewing upstream metadata, runtime requirements, and release changes, then
qualifying the resulting build inputs. The Lychee tool release is explicit in
[the documentation workflow](../../.github/workflows/docs.yml); its Action
revision and downloaded tool are separate inputs.

### Build inputs and toolchain qualification

[The root package manifest](../../package.json) owns exact Node (`volta.node`)
and npm (`packageManager`) versions. Package engine ranges state compatibility.
Most Node jobs use [the Node setup composite](../../.github/actions/setup-node/action.yml),
which reads that manifest and runs [the shared version check](../../scripts/validate-toolchain.mjs)
used by local aggregate validation, then prints runner platform diagnostics.

Before candidate approval, the `authorize` jobs in
[Apple](../../.github/workflows/apple-qualification.yml),
[Windows](../../.github/workflows/windows-qualification.yml) and
[Release](../../.github/workflows/release-qualification.yml) qualification
call `actions/setup-node` directly with the dispatch revision's `package.json`.
[Linux portable collection](../../.github/workflows/linux-portable-collection.yml)
also calls the action directly. It extracts the dispatch revision's manifest
to `.collection-source/package.json` so candidate code cannot authorize itself.
All four jobs disable package manager caching and skip the composite's version check.

For a baseline change, run a cold `npm ci` at the repository root and in
`desktop/`, then run each project's focused checks. Verify that neither
lockfile contains incidental resolution changes.

[`rust-toolchain.toml`](../../rust-toolchain.toml) owns the Rust release and local
components. [The Rust setup composite](../../.github/actions/setup-rust/action.yml)
derives its pinned Action input from that file and prints active compiler,
Cargo, and rustup selection. CI and aggregate local build/test/Clippy commands
use `--locked`; an incompatible committed resolution fails rather than silently
updating Cargo.lock. Formatting needs no dependency resolution.

Ordinary Windows Checks use `npm ci --omit=dev` after workspace cleanup.
The private root package declares Biome for generated-binding drift checks
and `ws` for the IPC controller and peer as direct dependencies. Keep optional
packages enabled for Biome's platform binary. Root `prepare` still configures
Git hooks. Use full `npm ci` for development so hook tools are available.
The separate root audit still covers the full lock, including dev dependencies.
The Actions npm cache
stores package downloads; it does not replace `npm ci` or cache `node_modules`.
Hosted Windows Rust checks use `package-lock.json` as the cache key input,
and Shared Desktop Checks use `desktop/package-lock.json`. Retained Rust
target and LFS caching are independent.

The reviewed Node 24 Action families require Actions runner >=2.327.1; checkout
credential use inside Docker container Actions requires >=2.329.0. The existing
Windows TORRENTNANO job in [run 40646889986](https://github.com/ryumiel/kiki/actions/runs/40646889986)
reported runner 2.338.0. Recheck this evidence when upgrading Actions or replacing
the runner. Windows cross-OS cache archives also require GNU tar and zstd; Git
Bash must remain available for the composite actions. Consult the upstream
[checkout](https://github.com/actions/checkout#whats-new),
[setup-node](https://github.com/actions/setup-node#breaking-changes), and
[cache requirements](https://github.com/actions/cache#pre-requisites) when
reviewing changes. Project Node and an Action's own JavaScript runtime are
separate inputs. macOS qualification cannot establish Windows native behavior;
record the actual platform, versions, and locked validation results.

### Job timeouts

Every job has an explicit timeout to prevent a hung process from consuming the
runner indefinitely:

| Job | Runner | Timeout |
|-----|--------|---------|
| `select` / `code-gate` | Ubuntu | 5 min each |
| `style` | Ubuntu | 10 min |
| `linux-rust` | Ubuntu | 20 min |
| `rust` | TORRENTNANO or GitHub-hosted Windows | 50 min |
| `unified-state-fixture` | Ubuntu | 15 min |
| `typescript-tests` | Ubuntu | 15 min |
| `desktop-tests` | Ubuntu | 10 min |
| `contract-validation` | Ubuntu | 15 min |
| Explicit Windows desktop/RC | GitHub-hosted Windows | 120 min |
| Explicit Apple native/RC | GitHub-hosted macOS ARM64 | 90 min |
| Explicit RC Linux Release | Ubuntu | 40 min |
| Explicit platform authorization | Ubuntu | 5 min each |
| Manual Linux collection source / worker | Ubuntu | 5 / 45 min |
| `desktop-ipc-boundary` | Ubuntu | 5 min |
| Docs validators / `docs-gate` | Ubuntu | 10 / 5 min |
| Audit selector / each audit | Ubuntu | 5 / 15 min |

---

## Windows coverage comparison collection

The bounded [Windows evidence wrapper](../../scripts/run-windows-native-evidence.ps1)
supports explicit `compare` and `products` operations for the `rust` lane's
coverage migration. Neither operation is automatically wired into ordinary CI.
Ordinary package-test migration instead uses the required Linux Rust job and
retained Windows checks on the same candidate, under the platform decision's
specific replacement conditions. These optional collection operations are not a
blanket prerequisite for that cohort. Full qualification and retirement remain
separate; no collector success is inferred from ordinary CI.

The [collector](../../scripts/windows-native-comparison.mjs) owns its exact
commands and consumes the [active native behavior selection](../../scripts/windows-native-selection.json).
`compare` compiles full and focused default-feature test selections, records
actual Cargo targets/features/executable digests, then lists and executes each
libtest in its package working directory. It uses the shared `pretty` listing
contract, rejects filtered or incomplete outcomes and checks required named native
witnesses. Historical source revision/whole-file pins are retired; current-run
selection and executable digests remain. Per-package doctests are separately listed/executed, including
compile-fail and Rust 2024 merged groups; their context is the recorded individual
package command, not the full workspace test context. Removed libtest and doctest
identities remain pending independently accepted Linux mappings. A zero-test
harness supplies compile evidence only, and ignored tests never supply required
native execution credit.

`products` explicitly installs locked desktop dependencies and builds frontend
assets before building normal dev CLI, headless and desktop executables. The
desktop build enables Tauri's `custom-protocol` dependency feature to embed the
built assets instead of assuming an ambient dev server. Each build has its own
compiler feature expectation; in particular, CLI/headless capability forwarding
does not imply the `runtime/default` label. Each exact executable is hash-bound
before and after the existing Windows normal-readiness smoke. The smoke proves
authenticated normal runtime readiness and zero owned processes after Job Object
termination; it does not prove graceful exit, frontend rendering, physical
devices or Release qualification. Finish this evidence before the later stripped
IPC build can overwrite a same-path executable. OpenXR and simulation IPC remain
independent obligations.

Both operations require an exact expected checkout and a fresh absolute output
directory whose parent already exists. Invoke the PowerShell wrapper, which
creates the controller inside the existing Windows Job Object and always stops
its descendants. The output contains `report.json`, complete numbered command
logs/argv/exit records, and the wrapper's separate `containment.json`; product
output also retains each normal-smoke report. The consumer must verify both the
collection report and successful zero-process containment receipt. Collection
completion alone cannot establish Linux replacement, native qualification or
retirement; those fields remain false. Missing/failing accepted mapping or the
current required behavior checks cannot be interpreted as comparison acceptance.

The collector has a 45-minute operation deadline and the wrapper a 46-minute
containment ceiling. These do not extend the ordinary job's 50-minute total
bound or demonstrate that setup, both test selections, products and uploads fit.
Failure, timeout or interruption retains partial diagnostics and fails the
operation. There is no automatic retry, extra cache run or implicit activation.
The [focused regression tests](../../scripts/windows-native-comparison.test.mjs)
exercise actual declared-toolchain libtest/rustdoc output, source receipt
validation, missing native witnesses and command failure capture; local formatter
tests are not Windows execution evidence.

## Isolated IPC Smoke Qualification

The end of `rust` builds `kiki-headless` and runs the ordinary
[`scripts/run-ipc-smoke.ps1`](../../scripts/run-ipc-smoke.ps1) smoke on Windows.
It selects dynamic loopback ports without reserving default ports, allowing
Kiki and DCS to remain running on the shared machine. It exercises the existing
`kiki-headless --simulate ready` and the dedicated WebSocket test peer in `scripts/ipc-smoke-peer.cjs`. It checks production
control/state servers, authenticated health/state access, handshake, state
synchronization, and a correlated successful tool result using simulated
execution. This does not qualify normal CLI/app bootstrap, Core audio, DCS,
devices, or cloud providers.

Each invocation of `scripts/run-ipc-smoke.ps1` has fresh credentials, distinct
loopback endpoints, an allowlisted environment and a new diagnostic directory.
It does not read installed app configuration or start simulator integrations.
Only connection-refused and short HTTP request timeouts during bounded listener
startup are retried; whole smoke attempts are not retried. An authenticated
protocol result establishes readiness rather than human log output.

A Windows 10+ kill-on-close Job Object contains the controller and its peers.
Membership is established atomically at process creation, with a noninherited
job handle and no breakaway fallback. Success, failure and timeout terminate the
owned job and verify zero active processes. Forced parent termination closes
the job handle and terminates its descendants. Unrelated processes are never
selected by executable name or default port.

The stronger [`scripts/ipc-smoke.windows.test.mjs`](../../scripts/ipc-smoke.windows.test.mjs)
qualification is manual/on-demand, outside regular CI. It remains required
change evidence for changes to isolation, endpoint selection or ownership,
containment, or process cleanup. It occupies the default Core/Rio and simulator
TCP/UDP ports defined by the harness with sentinels and verifies zero traffic
plus continuing sentinel liveness. It covers success, broken authentication,
early Core exit, timeout and forced parent cancellation, checking recorded owned
PIDs stop in every case. These checks are not waived when regular CI passes.

Only this explicit manual qualification requires the default ports to be free.
An occupied sentinel port makes it fail without stopping the existing owner;
schedule a suitable window rather than terminating unrelated applications.
Unique per-case stdout/stderr, endpoint, outcome and cleanup logs survive every
attempt under `logs/ipc-qualification-*/`; retain them with the tested revision
for review. Regular CI's `always()` upload instead preserves the ordinary
smoke's `logs/ipc-smoke-*/` diagnostics on success and failure. Tokens are not
written to either set of logs.

## VR Verification Expansion

Protocol v4 adds a checked-in C ABI and an OpenXR reader whose snapshot-copy
logic crosses the Rust/C++ boundary. CI covers that boundary as follows:

1. Rust-side VR shared-memory tests stay in the `rust` job beside the producer.
2. The same job configures `openxr-layer/`, builds `shmem_smoke`, and runs
   `scripts/run-openxr-smoke.ps1`. Configure, build and CTest native exit codes
   are checked immediately; `^shmem_smoke$` and `--no-tests=error` reject empty
   selection. Release checks remain executable and fixture mapping names are
   unique to the process/run, with preexisting mappings rejected. Native
   qualification runs with `-BinaryOnly` in ordinary CI to verify the actual
   Release binary's deliberate check failure. A nonzero exit and the deliberate
   assertion diagnostic are both required; launch failures are not evidence.
   After changes to the wrapper, CI invocation, CMake/test discovery or native
   failure handling, run the full local qualification command without
   `-BinaryOnly` (see [local commands](../getting-started.md#running-tests)).
   It also injects configure/build failures and exercises real empty CTest
   selection. Those wrapper controls do not run on ordinary PRs or pushes.
   Diagnostic logs are uploaded on every outcome; a failure fails the job.
3. `contract-validation` and desktop checks enforce schema drift and the
   desktop health contract.
4. Heavier contention or soak variants belong in a nightly or manually
   triggered workflow if the fast merge-gate smoke test becomes insufficient.
5. Commands added to CI should also appear in
   [getting-started.md](../getting-started.md) so failures are reproducible
   locally.

---

## Measured Self-Hosted Transition

The self-hosted transition happened in two stages. Commit
[`011ff0a`](https://github.com/ryumiel/kiki/commit/011ff0a1d15f42add7c2251bf8084b49405067f2)
recorded a 4m36s Rust job against an approximately 6.5-minute hosted-runner
baseline. [PR #34](https://github.com/ryumiel/kiki/pull/34) then removed the
remaining remote Rust target-cache transfer and recorded these warm-run results:

| Step | Before removal | After, warm | Observed change |
|------|----------------|-------------|-----------------|
| Rust cache restore | 3m48s | 0s | -3m48s |
| Cargo clippy | 16s | 1s | -15s |
| Cargo test | 50s | 16s | -34s |
| Build CLI binary | 14s | 5s | -9s |
| Total Rust job | ~6m | ~1m11s | ~-80% |

These figures document the cited CI runs during the migration. They should not
be treated as guaranteed timings for later code, hardware, or cold builds.

---

## Optimization History

| Date | Change | Impact at the time |
|------|--------|--------------------|
| 2026-03-15 | Bundle dependencies with hosted target cache (`v3`) | Avoided cross-VM dependency mtime mismatch recompilation |
| 2026-03-15 | Fix `vaicom_live_test` `CARGO_BIN_EXE_` | 440s → 0.01s by removing nested `cargo run` |
| 2026-03-15 | Add `git-restore-mtime` (`v4`) | Avoided workspace recompilation with the hosted cache |
| 2026-03-15 | Consolidate three Rust jobs and strip cache (`v5`) | Estimated approximately 42% billable-minute reduction |
| 2026-03-15 | Add concurrency, permissions, timeouts, and smoke retry | Added operational and security guardrails |
| 2026-03-16 | Fold IPC smoke into `rust` | Removed a Windows job, artifact hop, and duplicate LFS restore |
| 2026-03-16 | Share `target/dev` across tests and CLI build (`v6`) | Let the later build reuse compatible test output |
| 2026-03-19 | Move Rust to self-hosted Windows ([`011ff0a`](https://github.com/ryumiel/kiki/commit/011ff0a1d15f42add7c2251bf8084b49405067f2)) | Recorded 4m36s versus an approximately 6.5-minute hosted baseline |
| 2026-03-21 | Remove remote Rust target cache ([PR #34](https://github.com/ryumiel/kiki/pull/34)) | Eliminated a 3m48s restore; recorded a warm total of approximately 1m11s |
| 2026-03-27 | Restore dedicated LFS hydration ([PR #52](https://github.com/ryumiel/kiki/pull/52)) | Centralized cache saving for all five LFS-consuming jobs |

---

## Composite Actions

### `.github/actions/restore-lfs-cache`

The reusable action prepares all committed LFS inputs in each fresh private
Actions checkout and preserves exact-hit restore metadata. Scoped authentication,
central cache publication, and native fallback are described by the
[LFS operating guide](lfs-bandwidth-optimization.md).

---

## Reviewed and Rejected Alternatives

| Alternative | Why rejected |
|-------------|-------------|
| `sccache` for Rust compilation caching | The historical review rejected it without recording a Kiki benchmark. The upstream concerns are distinct: [issue #218](https://github.com/Mozilla-Actions/sccache-action/issues/218) requests skipping the action's binary download; [issue #238](https://github.com/Mozilla-Actions/sccache-action/issues/238) reports cache upload-rate limits and cache thrashing. Neither issue measures Kiki's performance. |
| Strip `target/clippy` or shared `target/dev` from the hosted cache | Rejected under the historical hosted strategy because it forced warm-run recompilation in the most expensive Windows steps. |
| Keep a standalone IPC smoke Windows job | The extra LFS restore and artifact hop outweighed the isolation benefit. |
| Keep fixture production inside Windows `rust` | The dedicated portable producer now supplies immutable current-run provenance to both consumers without waiting for the broad Windows workload. |
| Merge `typescript-tests` and `contract-validation` | Both consume the current-run fixture, but separate jobs preserve their distinct package checks: TypeScript tests versus codegen, schema, and focused integration validation. |
