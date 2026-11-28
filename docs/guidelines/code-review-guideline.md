# Code Review Guideline

**Applies to:** All code and documentation changes in the Kiki repository\
**Goal:** Catch correctness, safety, boundary, and maintainability issues before they land on `main`, while keeping reviews fast and focused.

---

## 1) Scope and satellite docs

Every PR must pass review before merge. The reviewer verifies the change is
correct, safe, aligned with project architecture, and does not silently break
cross-module boundaries.

Detailed review checks live in satellite docs:

- [review-rust.md](review-rust.md) — Rust: panic discipline, unsafe, async, serde, platform
- [review-go.md](review-go.md) - Go: package boundaries, protocol errors, goroutine lifetime and PCM ownership
- [review-typescript.md](review-typescript.md) — TypeScript: type safety, contracts, WebSocket, deps
- [review-domain.md](review-domain.md) — Domain: aviation safety, audio real-time, binary parsing, Tauri, VR, elevated helper, IPC boundary
- [error-handling.md](error-handling.md) — Rust+TS: typed errors, seams per process, non_exhaustive policy, UI boundary shape, message style
- [dependency-audit-guideline.md](dependency-audit-guideline.md) — Dependency audit findings, runtime exposure, temporary ignores, and lockfile scope

Related process docs:

- [CONTRIBUTING.md](../../CONTRIBUTING.md) — commit and PR policy
- [documentation-checklists.md](documentation-checklists.md) — doc-update triggers
- [Getting started](../getting-started.md#running-tests) — test guidance; [package.json](../../package.json) owns the full root script list
- For test changes, identify the regression each assertion can observe and check
  whether shared fixtures or reused outputs preserve that guarantee. See the
  [Testing Guideline](testing-guideline.md).

---

## 2) Review priorities

Review in this order. Stop and request changes on any blocking issue before
continuing deeper.

| Priority | Focus | Blocking? | Scope |
|----------|-------|-----------|-------|
| **P0** | Correctness and safety | Yes | Logic bugs, panic on untrusted input, undefined behavior, audio real-time violations, binary parsing safety. See satellites. |
| **P1** | Architectural boundaries | Yes | Contract/schema alignment, IPC boundary leaks, crate responsibility, Tauri command surface, VR SHM, elevated helper. See satellites. |
| **P2** | Tests and verification | Yes | New logic has tests, bug fixes have regression tests, all CI gates green. |
| **P3** | Maintainability | Nit | Naming, nesting depth, dead code, comments only for non-obvious invariants. |

CI must pass. The job layout and what each job runs are described in
[../ci/pipeline-architecture.md](../ci/pipeline-architecture.md). If CI fails,
re-run once; if it fails again, treat it as real.

---

## 3) Finding format

Use Kiki's P0-P3 priorities when writing findings. Keep each finding compact
enough to scan, but concrete enough that the author can act without guessing.

Recommended shape:

```text
[P<0-3>] <category>: <file or component reference>

Impact: <observable risk or broken behavior>
Recommendation: <specific correction or review direction>
```

Required parts:

- **Severity:** one of P0, P1, P2, or P3 from the priority table above.
- **Category:** the review concern, such as correctness, safety, boundary,
  verification, documentation, or maintainability.
- **Reference:** a file, line, component, contract, doc section, or workflow
  area specific enough for the author to find the issue.
- **Impact:** the observable risk to behavior, tests, contracts, docs,
  safety, operations, or maintainability.
- **Recommendation:** the expected correction or a focused direction for the
  author to investigate.

Ground findings in evidence from the diff, existing behavior, tests,
contracts, documentation, or maintainability concerns. Do not file findings
for preference-only rewrites, speculative future requirements, or checklist
items that are not in scope for the PR.

---

## 4) Review workflow

1. **Read the PR description first.**
2. **Check CI status.** If red, point the author to the failure before reviewing.
3. **Review contract and boundary changes first**, then tests, then implementation.
4. **Blocking vs. non-blocking:** prefix optional suggestions with `nit:`.
5. **Approve when all blocking issues are resolved.** Do not hold a PR for nits.

---

## 5) What reviewers should NOT do

- Do not request style-only changes not covered by existing lints.
- Do not block on hypothetical future requirements.
- Do not rewrite the PR in comments — name the problem, suggest a direction.
- Do not request changes you would not reject the PR over.

---

## 6) Documentation review

Do not approve a PR that changes externally visible behavior without the
corresponding doc update. Follow the
[Change Review Checklist](documentation-checklists.md).

For procedure-like changes, apply an additional workflow invariant lens only to
the procedure area touched by the PR. Procedure-like changes include workflow
docs, hook docs, harness assumptions, review policy, and agent-facing
procedures. When those topics are in scope, check that the change preserves or
clearly updates:

- sequencing rules, especially required gates before implementation, commit,
  push, PR, merge, or cleanup steps
- ownership boundaries, including which document, role, module, or worker owns
  the decision or artifact
- approval requirements and explicit "ask first" cases
- cleanup rules for branches, worktrees, generated artifacts, stale docs, and
  follow-up tracking
- retry, re-review, or escalation loops after failed validation, CI, review,
  or blocked work
- failure handling that tells the next actor when to stop, report, roll back,
  retry, or create follow-up work

Do not duplicate the Rust, TypeScript, or Kiki-domain satellite checklists in
this lens. Use those satellite docs for implementation-specific review detail.

---

## 7) Cross-boundary PRs

PRs touching multiple domains (Rust + TypeScript + contracts) need a reviewer
per affected domain, or a single reviewer with demonstrated familiarity across
those domains. When reviewers disagree, a domain-relevant third reviewer
breaks ties.

---

## 8) Agent-assisted review

- Run the same checks as a human reviewer, in the same priority order.
- Never approve your own authored code. A separate review pass is required.
- Cite specific lines: "Line 42: `unwrap()` on `socket.recv()` — network-facing path, will panic on connection reset. Use `context()` or match the error." Generic warnings without line references are not useful.
- Verify CI results rather than assuming correctness from code reading.

---
