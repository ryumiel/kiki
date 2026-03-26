# VR SHM Multi-Consumer Gap

## Affected Modules

- `crates/kiki-vr`
- `crates/kiki-vr-compositor`
- `openxr-layer`
- desktop VR preview wiring

## Impact

The current shared-memory transport only supports one reliable consumer at a time. When the desktop VR Preview and the OpenXR layer are both active, one consumer can miss updates or stop reflecting the latest overlay state.

## Why It Exists

The current transport was optimized around a single-producer, single-consumer triple buffer. That design kept the first production path simple and fast, but it did not leave room for multiple independent readers with their own cursors or acknowledgement state.

## Suggested Cleanup Direction

- Follow [ADR-014](../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md): replace the current
  SPSC triple-buffer with a Protocol v4 coherent frame publication model.
- Keep one producer and two fixed consumer roles (OpenXR and Preview) with explicit per-role slot
  reservations so the producer can reclaim slots safely without overwriting an in-flight read.
- Publish atlas and layout as one frame unit rather than as separate consumer-visible buffers.
- Preserve latest-frame semantics by dropping or coalescing updates under slot pressure instead of
  blocking the producer.
- Update [docs/ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md) in the same change if the wire format or consumer semantics change.

## Cleanup Trigger

This debt should be addressed when simultaneous in-headset rendering and desktop preview become part of the normal debug or operator workflow, or when additional tooling needs to subscribe to the same VR overlay stream.

## Priority

Medium

## Related Docs

- [docs/roadmap/README.md](../roadmap/README.md)
- [docs/ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md)
- [docs/adr/adr-014-vr-overlay-shm-multi-reader-protocol.md](../adr/adr-014-vr-overlay-shm-multi-reader-protocol.md)
- [docs/adr/adr-005-headless-core-mode.md](../adr/adr-005-headless-core-mode.md)
