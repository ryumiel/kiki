# ADR-014: VR Overlay SHM Multi-Reader Protocol

## Context

The current VR overlay shared-memory transport is Protocol v3, documented in
[../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md) and implemented by
`kiki-vr-compositor`, `kiki-vr`, and the C++ OpenXR layer. It uses separate
triple-buffered atlas and layout payloads with consumer-side index swapping.

That design was optimized for a single producer and a single consumer. It does
not support Kiki's remaining VR follow-through requirement: desktop preview and
the OpenXR layer must be able to consume the same live overlay stream at the
same time without corrupting each other's reads.

The current v3 design has two structural faults for that workflow:

- consumers mutate shared read state, so concurrent readers interfere with one
  another
- atlas and layout are published independently, so a consumer can observe a
  mixed-generation pair

Backward compatibility is not required for the next protocol revision. Kiki may
replace Protocol v3 with a lockstep Protocol v4 rollout across the Rust
producer, desktop preview, and OpenXR layer.

## Decision

Kiki will replace the current SPSC VR overlay SHM protocol with a fixed-role,
bounded multi-reader Protocol v4 built around coherent frame publication.

The approved v4 design is:

- one producer only
- two fixed consumer roles: OpenXR and desktop preview
- four full frame slots in shared memory
- each frame slot contains one coherent atlas plus layout snapshot
- consumers no longer mutate shared read or ready indices
- consumers reserve the frame they are currently reading through explicit
  per-role reservation fields
- the producer must not reuse the latest published slot or any slot named by a
  nonzero consumer reservation field
- if no reusable slot is available, the producer drops or coalesces the pending
  update instead of blocking or overwriting a reserved slot

The protocol-level synchronization model is:

- `latest_published_ref` is a single atomic publish token that packs the frame
  sequence and slot index into one `u64`
- `0` is reserved as an invalid token; valid published frame references start at
  frame sequence `1`
- the header also carries a `producer_session_id` so consumers can treat a
  producer restart as a new mapping epoch and discard stale local read state
- each frame slot carries slot-local seqlock markers (`write_seq_begin` and
  `write_seq_end`), the committed `frame_ref`, and the committed
  `frame_session_id`
- a consumer may accept a frame only when the slot markers match, are even, and
  the slot `frame_ref` matches the reservation target for the current producer
  session

Protocol v4 conformance requires these atomic rules in both Rust and C++:

- all atomic fields used for correctness (`producer_session_id`,
  `latest_published_ref`, both consumer-reservation fields, and both slot
  seqlock markers) use sequentially consistent loads and stores
- the producer writes both slot seqlock markers with the same odd value before
  mutating a slot
- the producer writes the full payload and the slot `frame_ref`
- the producer writes the slot `frame_session_id` to the current
  `producer_session_id`
- the producer writes both slot seqlock markers with the same matching even
  value only after the payload and `frame_ref` are fully committed
- the producer publishes `latest_published_ref` only after the slot has reached
  that committed even sequence
- on producer startup or remap, the producer publishes a new
  `producer_session_id` and resets `latest_published_ref` to `0` before making
  any new frame visible in that epoch; it does not destructively clear
  reservations or overwrite old slot contents in place as part of the epoch
  change
- a consumer loads `producer_session_id`, then `latest_published_ref`, stores
  its reservation for that exact frame token, reloads both
  `producer_session_id` and `latest_published_ref`, and retries if either one
  changed before the reservation became stable
- once a reservation is established, the consumer validates the slot by reading
  the seqlock markers, `frame_ref`, and `frame_session_id`, copies or consumes
  the slot snapshot, then accepts it only if the begin and end markers still
  match, are even, the slot `frame_ref` still matches the reservation token,
  the slot `frame_session_id` still matches the reserved session, and
  `producer_session_id` still matches the reserved session
- a consumer clears its reservation back to `0` when it finishes consuming that
  frame

The publication and reservation invariants are:

- atlas and layout are one frame unit; they are never published as independent
  consumer-visible payloads
- reservations protect decoded slot identity while they are nonzero; the
  producer excludes any reserved slot from reuse regardless of the reserved
  frame sequence
- producer startup on a fresh mapping begins with zero reservation and slot
  state; producer remap onto an existing live mapping must preserve any
  nonzero reservations and rely on `producer_session_id` plus per-slot
  `frame_session_id` to distinguish epochs safely
- a consumer must treat any observed `producer_session_id` change as an epoch
  reset: clear its reservation, discard the in-flight snapshot, and restart
  acquisition against the new epoch
- consumer liveness is not part of frame-publication correctness; if Kiki keeps
  per-consumer liveness reporting, it must be modeled as separate observability
  state rather than as SHM acquisition behavior
- Protocol v4 is a breaking protocol change and must roll out in lockstep

## Rationale

Fixed roles, coherent frames, and explicit reservations solve the current
reader-interference and mixed-generation failures without an unbounded protocol.

## Rejected alternatives

- Keep the v3 triple-buffer and add more consumer-side cursors.
  - Rejected because it keeps consumers in the business of mutating shared read
    state and does not solve coherent atlas plus layout publication — 2026-03-26.
- Passive readers over three frame slots with no consumer reservations.
  - Rejected because a producer can still overwrite a slot while a slow consumer
    is reading it — 2026-03-26.
- Duplicate the atlas stream per consumer.
  - Rejected because it doubles the already large atlas memory footprint and
    does not improve the protocol shape — 2026-03-26.
- General-purpose unbounded multi-reader protocol.
  - Rejected because Kiki only needs one producer and two known readers for this
    workflow; a fixed-role bounded design is simpler and sufficient — 2026-03-26.

## Consequences

Positive consequences:

- Preview and OpenXR can read concurrently without clobbering shared consumer
  cursor state.
- Atlas and layout become one coherent snapshot, removing mixed-generation
  reads.
- Slot reuse becomes bounded and explicit for Kiki's actual two-reader
  workflow.
- The protocol becomes easier to reason about than the current destructive
  consumer-acquire model.

Follow-on consequences:

- Protocol v4 requires coordinated updates to the Rust producer, Rust preview,
  generated C header, and C++ OpenXR reader.
- Protocol v4 is the implemented behavior; [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md)
  documents it and keeps v3 as historical reference.
- Health reporting in the VR bridge can no longer treat acquisition semantics as
  a proxy for consumer liveness.
- The protocol now treats atomic ordering as part of conformance rather than as
  an implementation detail.
- If Kiki later needs more than the fixed OpenXR and Preview consumer roles,
  that is a new protocol decision rather than a small extension to v4.

Risks and tradeoffs:

- The protocol is more explicit than v3 about slot reuse and memory ordering,
  but also more complex.
- Producer-side frame dropping is accepted under pressure because the desired
  behavior is latest-frame snapshot semantics rather than guaranteed delivery.
- The implementation must keep Rust and C++ atomic ordering and layout rules in
  sync.

## Decision history

- 2026-03-26 — created — [PR #50](https://github.com/ryumiel/kiki/pull/50)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-014-vr-overlay-shm-multi-reader-protocol.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82befc7a50c5b0e2629ac392c0fe0383843baf)
