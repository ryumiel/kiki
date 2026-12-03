# CI platform ownership and merge gates

## Context

Broad Windows validation currently gates portable consumers, and embedded audits
can suppress correctness checks. Package names alone do not account for
conditional tests, transitive feature activation, native applications or
ignored tests. The [pipeline architecture](../ci/pipeline-architecture.md)
describes the implemented topology; this decision defines its migration
contract. Accepting this decision does not establish that replacement jobs,
checks or enforcement settings exist.

## Decision

Linux owns broad portable Rust/TypeScript tests and independent fixture
production. Native lanes retain platform behavior, features and supported
applications. Compile/link evidence and execution evidence are separate.
Broad Windows duplication retires only after accepted coverage comparison.
Correctness and dependency audits remain independently observable; audit
failures do not block the intended correctness merge result. Audit ownership,
triage and reporting are defined only by the
[dependency audit guideline](../guidelines/dependency-audit-guideline.md#8-independent-audit-reporting).

### Platform and application ownership

The active build policy records platform/product selections and required features.
Cargo metadata and current executables supply test discovery; the table assigns
behavior responsibilities without freezing test-name inventories.

| Owner | Required behavior and applications | Limits |
| --- | --- | --- |
| Linux portable (#385) | Broad portable core/API/DCS/speech/runtime/tools/test-util tests, Unix process execution, headless and CLI build/startup/cleanup; explicit feature resolution; Rio peer prebuild and deterministic simulation; serialization fixture | Select packages explicitly; full-workspace no-default-features is not an accepted feature policy. Linux desktop/frontend logic is covered separately; no full Linux Tauri application build is introduced by this batch |
| Windows native (#386) | Windows process/Job Object behavior, default/native audio/gamepad/Vosk combinations, tools/CLI and headless/native desktop build/startup/cleanup, VR producer/compositor/shared-memory and DirectWrite execution, OpenXR C++ reader smoke | No live DCS, microphone, HOTAS or VR headset requirement for offline checks. A no-op non-Windows placeholder never proves Windows behavior |
| Apple native (#387) | ARM64 macOS client transport/media execution, offline-native and offline-remote tests, native macOS application and applicable CLI/headless build/startup/cleanup; iOS aarch64 Simulator Rust/Swift/app/library-test compile/link | Simulator execution needs separate boot/audio qualification; physical device, signing and publishing remain separate. Confirm Xcode/SDK/runtime compatibility before selecting runner image |
| Frontend (#389/#390) | Rio build/tests and desktop Vite/TypeScript build/tests on Linux; scenario-by-scenario portable browser classification | Existing native E2E remains advisory until individually qualified and explicitly promoted |
| Release (#391) | Clean Windows x86_64 native desktop/CLI/headless and applicable VR/OpenXR artifacts; macOS ARM64 app/CLI/headless; unsigned ARM64 iOS Simulator app/library-test builds, with offline smokes where executable | Explicit manual/RC qualification only, with candidate-bound diagnostics. Linux portable Core/CLI/headless release artifacts are orchestrated by #391 with explicit no-default-features and actual normal offline smokes. Full Linux GUI, physical iOS and distribution are outside this batch; Intel Mac remains unsupported under the getting-started guide |

Actual Linux Tauri tray registration, window visibility/focus and D-Bus GUI effects remain outside portable qualification. Existing platform assertions and filesystem-only bootstrap tests prove their own boundaries; supported Windows/Apple native obligations remain unchanged. Review source changes for lost assertions, newly unsupported behavior and feature responsibilities. Fixed source/region hashes and exhaustive cfg/source-owner ledgers are not required. Removing those alarms transfers historical test-removal and excluded-file scope review to code review; current execution does not prove those changes harmless.

### Lane inventory and retirement

Discover current applicable Cargo targets from locked metadata and actual compiler records. Independently list each emitted executable before its execution and compare complete outcomes with that listing. Newly added tests run without updating checked-in names or counts. Missing/duplicate current harnesses, incomplete outcomes, failures, unowned ignores and unexpectedly empty required behavior suites fail. Empty harnesses receive compile-only credit, not execution credit. Never derive the expected current listing from successful execution output.

Retire migration-time test names/counts, imported inventory provenance and selection digests, pending-inventory promotion and the Apple historical supplement. They are not prerequisites for current product execution. Retain explicit product/target/default-feature and optional-feature selections, native behavior families, justified ignored tests and required output roles. Validate current compiler/feature/configuration evidence rather than a frozen list of every compiler context. Known hardware/live-service exclusions retain their reason and revisit condition; ignored tests cannot silently become passing execution.

The same retirement applies when a shared release validator previously invoked the historical gates. Preserve actual release jobs, activation/authorization, receipt formats, current candidate/compiler/output integrity, real tests/builds/journeys/lifecycles and owned cleanup. Delete only regression cases whose sole purpose was enforcing the retired bookkeeping; preserve failures for the retained current-run guarantees. No replacement inventory framework or release redesign follows.

Before omitting a portable Windows test invocation from ordinary CI, map its actual target, test names/assertions and default features to passing required Linux execution on the same candidate. Use current discovery and still-applicable baseline results; a separate full baseline/carrier, whole-primary qualification or captured snapshot is not a blanket prerequisite for an independent cohort. Retained Windows native/default-feature tests and existing build/smoke obligations must still pass. Mixed or unproven cases remain on Windows. #385/#386 accept the specific replacement through normal CI; captured acceptance holds only its affected checks and #392 cache results are irrelevant. These exclusions are CI-only: full local Windows workspace tests and comprehensive local validation remain available unchanged.

Ordinary Windows CI runs the complete normal-default `kiki-core` suite,
including doctests, while Linux retains its complete core selection. This
bounded duplication avoids namespace filters and their dedicated inventory
validator, and automatically includes newly added Windows core tests. The
other accepted portable package exclusions remain unchanged. This decision
preserves current discovery and native qualification checks without a historical
coverage ledger.

### Gate selection and results

Standalone source tests may compile directly with rustc rather than Cargo. Authenticate source and harness against the selected checkout, declared compiler/target, executable bytes and complete raw listings/outcomes. Missing, changed or forged current evidence fails. The collector retains actual YAML-enabled/disabled tests, the exact ignored runtime fallback on the same executable, source suites, lifecycles and simulation. It remains collection-only and cannot establish native/RC qualification or otherwise unverified captured compatibility.

The fixed check display names are `Code Gate` and `Documentation Gate`, unique across workflows. Both workflows remain eligible on every PR and default-branch push, including documentation-only changes; no workflow-level path filter hides either result. No merge queue is currently claimed. If introduced, merge_group support and its revision semantics are qualified before enablement.

A bounded selector reads the complete base-to-head changed-path set, including renamed/deleted paths, with explicit base/head identities. It returns a versioned schema with explicit booleans for each known lane and reasons. Unknown paths conservatively select all applicable ordinary correctness/native lanes. Full Apple qualification and Windows desktop E2E are separate explicit manual/RC workloads, never selected by ordinary changed paths. Shared Cargo/npm manifests/lockfiles, toolchains, build scripts, contracts/codegen, workflow/actions/selectors and manifest changes select all affected consumers/native lanes. Mixed docs/code changes take the union. Documentation Gate retains existing hard validators for all changes; coverage/conformance remain advisory.

No missing/empty/base-unavailable/truncated/malformed/unknown-selector-version output may mean an empty selection. Enumeration and selector failures fail the gate; normal unknown paths conservatively select coverage. A lane is allowed to skip only after a successful validated explicit false selection, with recorded reason; advisory status is separate and never an implicit skip. Gate jobs use direct needs for every obligation they assess, run after upstream failures with bounded always-eligible evaluation, and require selection success plus success for every selected required job. Failure, cancellation, absent/unknown result or unexpected skip fails closed. Deliberate unselected skips are accepted only through that selector proof. Retrying qualification cannot discard failed attempts; capture all diagnostics and document any allowed retry semantics.

Required negative cases: forced required-test failure, cancelled prerequisite, missing job/result, unexpected selected skip, malformed/empty selector output, unavailable base, incomplete path enumeration, unknown path, renamed/deleted shared input, mixed docs/code changes, fixture mismatch, advisory audit failure and docs-advisory failure. The last two preserve correctness eligibility/result, while their own visible result remains failing.

### Fixture production and custody

Issue #385 moves JSON production to an independent Linux serialization test, not a cache. After successful schema validation, publish payload plus provenance binding repository, exact checkout SHA (including test-merge SHA when used), run ID/attempt, producer identity, target/features/profile/toolchain, schema identity and payload SHA-256. Artifact upload is required and named by the implementation. Consumers compare all required identity/configuration fields against expected producer/run inputs and verify the digest before parsing. Missing, stale, malformed, wrong-run, wrong-commit/configuration/schema or digest-mismatched artifacts fail the consumer and Code Gate. No regeneration/fallback to checked-out or cached JSON. Each consumer runs its own schema/semantic tests. The prebuilt executable IPC peer is separately qualified and cannot be replaced by the JSON artifact.

### Runner resources and trust

Ordinary Windows validation retains all test invocations without an accepted
specific Linux replacement. Windows native validation and qualification workflows
target GitHub-hosted Windows X64 runners. Source preparation alone does not
establish migration: retire existing self-hosted execution only after hosted
toolchains/assets, native execution, builds and cleanup have passed on the
combined candidate. Entrypoint availability alone does not establish migration.
Private repository access does not make every PR safe for a persistent runner.
The maintainer must establish trusted authorship/revision and runner isolation
before executing PR code there; approval alone is not isolation. Untrusted
changes wait for a safe, authorized runner route and are not skipped as passing
native coverage. No persistent target output or machine-specific configuration
supplies correctness evidence. Retain read-only permissions, no provider
credentials in offline qualification, owned endpoints/processes and bounded
cleanup with diagnostics. Do not execute untrusted PR code through privileged
`pull_request_target`.
GitHub's [self-hosted runner security guidance](https://docs.github.com/en/actions/reference/security/secure-use#hardening-for-self-hosted-runners)
owns the platform constraints.

Apple CI uses standard GitHub-hosted ARM64 macOS with cost-aware bounded
execution. Before each attempt, the execution owner checks fresh included usage,
records job counts and timeout-based cost, and flags likely overage. Included
usage is shared and is not reserved; execution may incur standard charges after
it is consumed. Billing settings remain unchanged, and larger-runner upgrades
are outside this authorization. Each attempt requires explicit release; failed
or incomplete attempts do not authorize an unbounded retry sequence. Verify a
compatible runner image, Xcode, SDK and Simulator runtime before qualification.
Unavailable compatible tools remain an execution limitation, not permission to
omit native qualification.

### Qualification and promotion

Full Apple qualification and Windows native desktop E2E run only on an explicit
manual request or explicit release-candidate request, through independent
entrypoints. They never run automatically on PRs, pushes or recurring schedules.
Ordinary Code Gate requires the Linux replacements and retained Windows
checks together, alongside current portable and focused native behavior checks. Ordinary migration does not require full qualification. Omitted heavy work supplies neither Code Gate failure nor
native-success evidence. Manual entrypoint availability alone does not establish
current-source native execution or RC clean Release qualification.

Ordinary PR CI verifies the proposed test merge, so manual native qualification binds its evidence to the exact landed commit the workers run.
Manual qualification resolves a SHA or tag to one commit in the trusted main dispatch revision’s history. Each worker and current receipt binds that `qualified_commit_sha`. Historical reports retain their original identities. RC qualification requires
both heavy platform workloads plus Linux portable Release and clean release-profile builds and offline artifact
startup/cleanup where executable. The evaluator requires completed successful
results and candidate/run/attempt/workload/profile/toolchain-bound evidence.
Failed, cancelled, missing, stale, mismatched or unexpectedly skipped proof
fails closed, retaining diagnostics. Debug/unsigned historical Apple success is
preserved for its actual inputs; it cannot prove release profiles or later
feature changes. No signing, distribution or physical-device claim follows.

Apple promotion requires proven runner/tool availability, actual native test identities executed, app build and owned startup/cleanup, unsigned Simulator compile/link, clean and representative changed-input runs, and forced failure/skip propagation through #384. A compile-only success cannot promote native execution. If unavailable, #387 remains unresolved or requires an explicit umbrella-scope exclusion.

Issue #390 may classify and qualify advisory scenarios after this contract is accepted. Move browser scenarios only after same-assertion Linux equivalence and isolated fixture lifecycle are proven. Required promotion is conditional on #384 and requires intentional failure, cleanup on failure, diagnostic capture and representative repeatability. Remaining advisories carry a concrete follow-up. Promotion does not become a completion requirement here; no unconditional new dependency edge is introduced.

### Enforcement migration

Use server-side required statuses when actually configured; otherwise retain
explicit manual verification through the
[contribution policy](../../CONTRIBUTING.md#merge-verification) and
[merge procedure](../../WORKFLOW.md#verifying-a-merge).
After the base advances, the merger applies that contribution policy to each
ordinary PR verification claim. CI still reports the actual tested revision,
with fixture custody bound to that revision. The aggregate retains its
selection and evidence requirements. Release qualification retains its
candidate-specific evidence requirements.

Before retiring required names, enumerate actual branch protection and applicable
rules, including expected GitHub App, branch targeting, strictness and bypass
actors. Make replacements report and prove positive/negative cases, configure
replacement enforcement where authorized, re-read it, then remove obsolete names.
If there are no old required statuses, record that fact. Missing configuration,
access errors and confirmed product/plan limitations are different findings.
Unavailable enforcement is not described as configured.

GitHub can accept skipped or neutral checks, and downstream jobs can skip after
upstream failures; the explicit result evaluator above is therefore required.
See [required-check troubleshooting](https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/troubleshooting-required-status-checks)
and the [needs context](https://docs.github.com/en/actions/reference/workflows-and-actions/contexts#needs-context).
Any future merge queue must qualify `merge_group` checks before enablement.

## Rationale

The split removes avoidable portable work from Windows while retaining native
proof. Explicit ownership prevents placeholders, ignored tests and feature
unification from hiding lost execution coverage. Stable aggregate results make
path routing and failure propagation reviewable. Independent audit failures
remain actionable without suppressing correctness or fixture evidence. A
bounded Apple cost review separates execution authority from proof that a runner
is available or qualification has passed.

## Rejected alternatives

- Permanent full Windows duplication retains coupling and has no retirement
  condition.
- Package-name-only or Windows-substring classification misses conditional
  branches, transitive features and placeholders.
- Compile-only replacements do not demonstrate native execution behavior.
- Accepting every skip or green overall workflow permits missing obligations.
- Implicit promotion of audit or documentation advisories changes accepted
  policy and can suppress independent correctness evidence.

## Consequences

The [CI architecture](../ci/pipeline-architecture.md#platform-migration-contract)
tracks the implementation boundary. Each implementing change updates its owning
operating documentation and active validation together. The current-run validators
realize this decision; they do not create a second policy owner. Public runtime IPC/schema changes are outside this decision.

Release qualification provides persistent explicit manual/RC clean build and
offline artifact smoke entrypoints. No recurring heavy schedule is authorized. Cache experiments remain
independent of platform delivery; a fixed no-wrapper baseline is valid. Profile
work coordinates with [#88](https://github.com/ryumiel/kiki/issues/88), without
absorbing or closing it. Actual runner access, native execution, required-check
migration and coverage acceptance remain implementation proof obligations.
