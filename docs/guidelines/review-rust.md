# Rust Review Checks

**Applies to:** All Rust code changes in the Kiki repository\
**Parent:** [code-review-guideline.md](code-review-guideline.md)

Each item is tagged with a priority level from the
[review priority table](code-review-guideline.md#2-review-priorities).

---

## 1) Clippy compliance — P2

The CI runs `cargo clippy --workspace --all-targets -- -D warnings`. If a lint is suppressed
with `#[allow(...)]`, the suppression must have a justifying comment explaining
why the lint does not apply.

---

## 2) Panic discipline — P0

No `unwrap()` or `expect()` on user-facing or network-facing paths.

**Exemptions:**

- **Test code:** `unwrap()` and `expect()` are freely permitted in `#[cfg(test)]` modules and integration tests.
- **Startup initialization:** `expect()` with a descriptive message is acceptable during one-time startup (e.g., `expect("failed to bind listener")`).
- **Infallible contexts:** Static regexes (`Regex::new` on a literal), compile-time constants, and other provably infallible operations may use `unwrap()`.

---

## 3) Error propagation — P0

Errors should propagate with enough context to diagnose. Use `.context()` or
equivalent to add caller information. Avoid swallowing errors silently; if an
error is intentionally ignored, add a brief comment explaining why.

Library and reusable module boundaries should not expose `Result<_, String>`.
Prefer typed error enums, usually derived with `thiserror`, so callers and
tests can match variants instead of parsing text.

`Box<dyn Error>` or `anyhow::Error` is acceptable only at explicit erasure
seams such as process-entry functions, presentation shims, or trait-object
boundaries where heterogeneous implementations must converge. Those seams
should be called out in owning module docs so the erasure stays intentional.

See [error-handling.md](error-handling.md) for the full policy (seams per process, `#[non_exhaustive]` rule, `anyhow` mandatory at log-and-die/examples/build.rs, UI-boundary serialization shape, message style).

---

## 4) Unsafe code — P0

No `unsafe` without a `// SAFETY:` comment justifying the invariant. Reviewers
should verify that the safety comment exists and that the stated invariant is
plausible.

For platform-specific unsafe (COM interop, shared memory, Windows job objects),
tag the original author for review if you are unsure about the invariant.

**Recommendation:** Crates with non-trivial unsafe should add
`#![deny(unsafe_op_in_unsafe_fn)]` to their crate root. This forces each unsafe
operation inside an unsafe function to be explicitly marked, preventing
accidental reliance on the outer `unsafe fn` block.

---

## 5) Ownership and lifetimes — P1

Prefer owned types at API boundaries. Watch for unnecessary `clone()` that
hides ownership design issues.

`'static` lifetime bounds are **expected** for `tokio::spawn` futures — this is
normal async Rust. Only flag `'static` on non-async API boundaries where it
unnecessarily restricts callers.

---

## 6) Async and concurrency — P1

Kiki uses `tokio` for telemetry ingestion, audio capture, and IPC. Review
`tokio::spawn` boundaries for proper cancellation and error handling.

For `Arc<Mutex<_>>` patterns, the core issue is **holding locks across `.await`
points**: this causes deadlocks and blocks the runtime. Narrow lock scope:
lock, read/write, drop immediately. The critical section must not perform I/O
or await.

Prefer channels (`tokio::sync::mpsc`, `broadcast`) for inter-task communication
over shared mutable state where feasible.

---

## 7) Serialization and serde — P1

Types crossing the IPC boundary use `serde`. Check:

- Wire-format types should NOT use `#[serde(rename_all = "camelCase")]` — snake_case is the convention per [ADR-019](../adr/wire-format-naming-convention.md). Flag any camelCase rename annotations unless they fall under an [ADR-019](../adr/wire-format-naming-convention.md) exception (Rust keyword avoidance, external protocol conformance, or enum discriminator tags).
- New fields on existing types have `#[serde(default)]` if the sender may not include them (forward compatibility).
- Do not use `#[serde(deny_unknown_fields)]` on types that need to be forward-compatible.
- Enum serialization strategy (externally tagged, internally tagged, adjacently tagged, untagged) must match the contract.

Spot-check these during review. The `validate:contracts` CI job validates the
TypeScript side exhaustively. For Rust types, spot-check serde attributes
during review until Rust-side contract validation is automated.

---

## 8) Platform dependencies — P1

Kiki targets Windows. Review `#[cfg(target_os = "windows")]` blocks for
correctness and ensure non-Windows paths (if any) degrade gracefully for
development and CI purposes.

---

## 9) Function complexity — P3

Consider **nesting depth** over raw line count for Rust. A flat `match`
dispatcher may exceed 50 lines without being complex. Deep nesting (3+ levels
of conditionals/loops) is a stronger signal of complexity than length alone.

This is a nit, not blocking.

---

## 10) Dependency supply chain — P1

New Rust crate dependencies need justification in the PR description,
especially for Windows-specific crates. Consider: Is the crate maintained?
Does it pull in a large transitive dependency tree? Could a simpler alternative
or manual implementation suffice?

For audit findings, transitive advisories, temporary ignores, and `Cargo.lock`
review expectations, use the
[Dependency Audit Guideline](dependency-audit-guideline.md).

For a crate split or feature change, check which consumers need each dependency
and which product or test build verifies the new boundary. Check build-time
claims against the affected command. See [Rust Build and Crate Boundaries](rust-build-and-crate-boundaries.md).
