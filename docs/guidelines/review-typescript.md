# TypeScript Review Checks

**Applies to:** All TypeScript code changes in Kiki, primarily the [desktop frontend](../../desktop/)\
**Parent:** [code-review-guideline.md](code-review-guideline.md)

Each item is tagged with a priority level from the
[review priority table](code-review-guideline.md#2-review-priorities).

---

## 1) Type safety — P1

The [desktop TypeScript configuration](../../desktop/tsconfig.json) enables strict mode. Do not use `any`
in production code. Prefer narrowing and discriminated unions over type
assertions.

**Exemption:** Test files may use `as any` for private member access and mock
construction where strict typing would add ceremony without safety value.

---

## 2) Contract types — P1

TypeScript types that correspond to `contracts/*.schema.json` must be kept in
sync. If the schema changes, the types must change in the same PR.

Use the [contract registry](../../contracts/README.md) to identify the authoritative
source. `npm run validate:contracts` checks schema contracts and `npm run validate:tsrs`
checks generated desktop bindings against their Rust types. Spot-check changed types
against their source during review.

---

## 3) Error handling — P1

Async functions should handle rejections. Avoid fire-and-forget promises.
WebSocket message handlers must tolerate malformed input without crashing.

Review WebSocket code specifically for:

- **Send-on-closed-socket guards:** Verify that sends check connection state or catch send errors.
- **Backpressure and buffer limits:** Unbounded message queuing can exhaust memory. Check for buffer size limits or flow control.
- **Reconnection with bounded retry:** Reconnection logic should have a maximum retry count or exponential backoff with a ceiling. Unbounded retry loops are a liveness risk.

---

## 4) Dependencies — P3

New runtime dependencies need justification. For simple tasks in Node tooling,
prefer Node built-ins over adding packages.

For npm audit findings, temporary ignores or overrides, runtime exposure, and
`package-lock.json` review expectations across root tooling and desktop,
use the [Dependency Audit Guideline](dependency-audit-guideline.md).
References to `rio/` describe the retired TypeScript package. [Go Rio](../../kiki-rio/go.mod)
uses Go modules.
