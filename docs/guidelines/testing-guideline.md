# Testing Guideline

Apply these design criteria to tests in every language, as well as to product
build checks and CI policy checks. Rust-specific placement rules follow the
general guidance.

## Test design and responsibilities

Start with a concrete Kiki regression the test should detect. Put the assertion
at the lowest boundary that can observe it, then add broader coverage for
failures that only occur when components are wired together.

| Check | Responsibility |
| --- | --- |
| Unit test | The owning module verifies its rules, transformations, and error handling. Supply controlled inputs for dependencies and isolate mutable fixtures per test. |
| Integration test | The owning crate or subsystem verifies interaction through a public API or a real boundary such as UDP, IPC, the filesystem, or a child process. Exercise the real boundary when its behavior is part of the claim. |
| Contract or generated-binding check | The contract producer and consumers verify schema, fixture provenance, serialization compatibility, or generated output drift. For example, `validate:tsrs` checks the shared Rust types and checked-in TypeScript bindings independently of the Desktop product link. |
| Product or platform check | Build the product to verify that it links. Run the resulting executable to check roles, startup, or shutdown. Inspect the package when the claim concerns bundled resources. See the [platform qualification scope](../getting-started.md#platform-qualification-scope). |
| CI policy test | The script or workflow that owns the policy verifies job selection, fallback, and failure handling with controlled inputs. Keep a real tool invocation where output compatibility or the external boundary itself is part of the claim. |

When a worker can signal readiness or completion, use that signal with a bounded
failure timeout. When elapsed time is part of the behavior, use a controllable
clock if the component reads that clock.

## Share setup and isolate state

Share expensive setup when consumers need equivalent inputs and configuration
and one test's actions cannot change another test's result. Examples include
read-only fixtures and a server or browser process that gives each test an
independent session. Choose the lifetime of the shared resource to match the
checks that use it.

Give each test ownership of mutable state that can affect its assertions,
including writable paths, environment overrides, connections, and child process
lifetimes. Preserve cleanup after a failure. If a real resource requires
exclusive access, serialize the checks that use it and keep unrelated checks
independent.

## Reuse build and fixture outputs

Reuse an output when it was produced successfully from the inputs and
configuration the consumer requires and it can demonstrate the same property
as a fresh build or fixture. Make the producer and input identity explicit.
Validate the relevant source revision, configuration, or content identity when
passing an artifact between jobs or between independent invocations.

When the current build fails or the output cannot be matched to its inputs,
fail the dependent check. A check about what ships, such as which modules are in a production
bundle, belongs with the real product build and its output.

## Distinguish structural and performance changes

Judge a structural change by whether it clarifies ownership, removes repeated
preparation, or improves isolation while preserving the assertions that can
detect regressions. Judge a speed claim by comparable elapsed time on the path
developers wait for, such as the full local validation run or the CI gate.
Fewer builds, processes, or slow cases can explain an improvement. Verify its
effect on elapsed time separately, since work can overlap or shift to another
stage. See [CI and local timing collection](../ci/pipeline-architecture.md#ordinary-validation-timings).

## Testing how Rio uses Git

For Memory tests and independent reviews, apply the
[operator trust boundary](../specs/rio-memory-sources.md#operator-trust-boundary).
Identify an ordinary operation that can cause the failure. Preserve coverage
for concurrent edits, branch changes, conflicts, registration scope, permission
revocation, unintended transfers and overwrites. A case that requires malicious
same-user manipulation alone does not establish a defect. Leave Git object
integrity testing to Git.

State the Rio regression the test must catch first. If controlled Git output,
exit status, and errors can expose it, run **zero Git processes** across setup,
helpers, and the Rio code under test. Exercise Rio's command construction and
decision logic. Check the actual command, arguments, relevant environment and
standard input, then supply the response for that request. Fail on unexpected
or missing requests. Assert the result and any effects that must not occur.
Do not return unconditional success or reimplement Git.

For example, check how Rio handles a conflict, discards a citation after a
revision changes, or blocks a write after permission is revoked. Keep the
actual permission and state transitions even when Git responses are controlled.

Separate these cases from the smallest set of real Git checks needed to expose
a specific command compatibility or repository interaction defect. Calling a
save, lookup, or recovery path alone does not justify running Git. For each
retained check, record the call counts by command, the Rio regression it
detects, why controlled responses would miss it, and whether another check
already covers that interaction.

## Examples

- **Git and Git LFS.** The CI selector test supplies Git's NUL-delimited path
  output to verify that Kiki considers deleted paths and both sides of a rename.
  Controlled Git responses also cover Kiki's complete-hit,
  miss, partial-hit, and incomplete-inventory paths. The separate real Git LFS
  check covers restoring local objects and transferring only the missing object.
  Each policy case can exercise the same Kiki preparation code without creating
  its own repository or repeating a transfer. See the [CI selector tests](../../scripts/ci-policy.test.mjs)
  and [LFS preparation tests](../../scripts/prepare-lfs-assets.test.mjs).
- **Jester command delivery.** The Runtime test dispatches commands and reads
  real VAICOM loopback UDP packets. A marker sent through the same ordered path
  bounds packet collection, so each case can check the expected payload and
  exactly one action. If the marker never arrives, the test times out.
  See the [Jester journey tests](../../crates/kiki-runtime/src/runtime/journey_tests.rs).
- **Windows Desktop product roles.** The standalone Desktop package build
  owns linking the three product executables. The role check launches those
  same files and verifies their roles. The workspace test harness separately
  covers startup and lifecycle failure paths. See the [Desktop role check](../../crates/kiki-desktop/src/README.md#native-test-diagnostics).

Use [Rust Build and Crate Boundaries](rust-build-and-crate-boundaries.md) when
a change moves code or test fixtures between packages.

## Rust test placement

- Keep small unit tests in the implementation file in a `#[cfg(test)] mod tests { ... }` block.
- When the tests or their fixtures grow, put the unit tests in `<module>/tests.rs`
  and declare `#[cfg(test)] mod tests;` in the implementation module.
- Convert an existing `<module>_tests.rs` to `<module>/tests.rs` when working on
  its owning module. Keep test names that subprocesses, scripts, or CI select
  explicitly, or update the callers with the move.
- Use a crate's root `tests/` directory for Cargo integration tests that exercise
  its public API or run a shipped executable.
