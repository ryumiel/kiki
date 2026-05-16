# Code Review Guideline

**Status:** Draft\
**Applies to:** All code and documentation changes in the Kiki repository\
**Goal:** Catch correctness, safety, boundary, and maintainability issues before they land on `main`, while keeping reviews fast and focused.

---

## 1) Scope and satellite docs

Every PR must pass review before merge. The reviewer verifies the change is
correct, safe, aligned with project architecture, and does not silently break
cross-module boundaries.

Detailed review checks live in satellite docs:

- [review-rust.md](review-rust.md) — Rust: panic discipline, unsafe, async, serde, platform
- [review-typescript.md](review-typescript.md) — TypeScript: type safety, contracts, WebSocket, deps
- [review-domain.md](review-domain.md) — Domain: aviation safety, audio real-time, binary parsing, Tauri, VR, elevated helper, IPC boundary
- [error-handling.md](error-handling.md) — Rust+TS: typed errors, seams per process, non_exhaustive policy, UI boundary shape, message style
- [dependency-audit-guideline.md](dependency-audit-guideline.md) — Dependency audit findings, runtime exposure, temporary ignores, and lockfile scope

Related process docs:

- [CONTRIBUTING.md](../../CONTRIBUTING.md) — commit and PR policy
- [documentation-checklists.md](documentation-checklists.md) — doc-update triggers
- [AGENTS.md](../../AGENTS.md#how-to-test) — full test command list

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

CI must pass. CI tests `kiki-core` only — workspace-wide `cargo test` is a
local step. If CI fails, re-run once; if it fails again, treat it as real.

---

## 3) Review workflow

1. **Read the PR description first.**
2. **Check CI status.** If red, point the author to the failure before reviewing.
3. **Review contract and boundary changes first**, then tests, then implementation.
4. **Blocking vs. non-blocking:** prefix optional suggestions with `nit:`.
5. **Approve when all blocking issues are resolved.** Do not hold a PR for nits.

---

## 4) What reviewers should NOT do

- Do not request style-only changes not covered by existing lints.
- Do not block on hypothetical future requirements.
- Do not rewrite the PR in comments — name the problem, suggest a direction.
- Do not request changes you would not reject the PR over.

---

## 5) Documentation review

Do not approve a PR that changes externally visible behavior without the
corresponding doc update. Follow the
[Change Review Checklist](documentation-checklists.md).

---

## 6) Cross-boundary PRs

PRs touching multiple domains (Rust + TypeScript + contracts) need a reviewer
per affected domain, or a single reviewer with demonstrated familiarity across
those domains. When reviewers disagree, a domain-relevant third reviewer
breaks ties.

---

## 7) Agent-assisted review

- Run the same checks as a human reviewer, in the same priority order.
- Never approve your own authored code. A separate review pass is required.
- Cite specific lines: "Line 42: `unwrap()` on `socket.recv()` — network-facing path, will panic on connection reset. Use `context()` or match the error." Generic warnings without line references are not useful.
- Verify CI results rather than assuming correctness from code reading.
