# Kiki Domain Review Checks

**Applies to:** Changes touching Kiki-specific domain logic, boundaries, and safety-critical paths\
**Parent:** [code-review-guideline.md](code-review-guideline.md)

Each item is tagged with a priority level from the
[review priority table](code-review-guideline.md#2-review-priorities).

---

## 1) Aviation-domain safety — P0

Kiki operates in a flight-simulation voice context. Misrouted intents, dropped
telemetry, or silent state corruption breaks the pilot experience.

Treat the following as high-scrutiny paths requiring careful review:

- Intent dispatch and routing
- State transitions in the unified state model
- Telemetry parsing and gauge denormalization

---

## 2) Audio real-time constraints — P0

`cpal` audio callbacks must NOT allocate, block, or perform unbounded work.
`Mutex::lock()` inside an audio callback is a blocking bug.

Use pre-allocated ring buffers and lock-free channels for audio data flow.

**Applies to:** `mixer.rs`, `capture.rs`, stream callbacks, and any code
invoked from a `cpal` callback context.

---

## 3) Binary protocol parsing — P0

DCS-BIOS UDP frames, audio WebSocket binary frames, and SHM structures are all
external binary input and must be treated as untrusted.

Check:

- Bounds validation on all length and offset fields before indexing.
- Integer overflow protection in address arithmetic.
- Graceful handling of truncated or malformed packets (return error, do not panic).
- No panicking on malformed input — `unwrap()` on slice indexing or length checks in parsing code is a P0 issue.

---

## 4) Tauri command surface — P1

New `#[tauri::command]` functions must validate all inputs received from the
frontend.

Destructive or privileged commands (process control, filesystem writes,
settings mutation) need appropriate guarding.

Keep the command surface minimal. Prefer events and SSE streams over adding
new commands when the communication pattern allows it.

---

## 5) VR shared memory — P1

Review atomic ordering in triple-buffer code: `Acquire` for reads, `Release`
for writes. Verify SHM layout correctness against the documented structure.

VR shared memory does not support backward compatibility — both the writer and
reader must match the current layout. Changes to the SHM structure are
inherently breaking.

---

## 6) DCS patcher — P1

`dcs-patcher` can self-elevate on Windows for protected DCS installation writes.
It also reads the Windows registry, stores rollback state under app data, and
can overwrite files under the DCS installation root.

Any change to the DCS patch flow deserves heightened scrutiny:

- Verify input validation on all paths and registry keys.
- Confirm the change does not expand the privilege surface unnecessarily.
- Review for path traversal or injection risks in filesystem operations.

---

## 7) Core/Rio boundary — P1

The Rust core and Rio communicate over IPC defined in
`contracts/`. Do not let implementation details leak across this boundary.

If a PR introduces a new message type or modifies an existing one, verify:

- The schema in `contracts/` is updated.
- Serialization matches on both sides.
- Both the Rust handler and TypeScript handler are updated.

Dependency remediation that touches Core, Rio, desktop/Tauri, audio,
WebSocket, IPC, or VR overlay surfaces must include the runtime exposure review
defined in the [Dependency Audit Guideline](dependency-audit-guideline.md).

---

## 8) Crate responsibility — P1

Each crate has a documented purpose in its `README.md`. Changes should not blur
crate boundaries. If new functionality does not fit an existing crate, discuss
before creating a new one.

---

## 9) Telemetry hot paths — P3

The following paths are performance-sensitive:

- DCS-BIOS UDP frame ingestion at ~30 Hz (memory map updates); downstream telemetry events throttled to ~4 Hz
- Audio mixing in real-time callbacks
- SSE state streaming to connected clients

Review changes in these paths for performance regressions: unnecessary
allocations, blocking I/O, or algorithmic complexity increases. This is a nit
unless the regression is clearly measurable.

---

## 10) Communication command verification — P1

Apply the [communication command verification policy](../../CONTRIBUTING.md#communication-command-verification):

- Check offline evidence for the layers affected by the change, including
  phrase recognition, recipient selection, rejection behavior, and outgoing
  message keys, IDs, and parameters where relevant.
- Distinguish catalog consistency, recognition tests, and command-boundary
  tests from observed simulator behavior; record gaps without claiming live
  execution from a successful send or mock response.
- Do not require live DCS testing for development, audit completion, or merge.
  Keep live tools available for optional troubleshooting.
