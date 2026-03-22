# Audio Callback Panic Safety

## Affected Modules

- `crates/kiki-runtime` (capture.rs, mixer.rs)
- `crates/kiki-core` (AudioHealthSnapshot)

## Impact

### Capture callback (capture.rs:678-702)

Very low panic risk. The closure body is pure arithmetic, an SPSC ring buffer push, and a thread unpark. No heap allocation, no locking, no fallible operations on the hot path. No `catch_unwind` present. If it did panic, the OS audio thread would terminate silently — the drain thread and speech actor would stop receiving samples with no error signal.

The capture side already has `error_flag`, `last_error`, and `health_snapshot()` in `AudioHealthSnapshot`, but these cover cpal error callbacks only, not panics inside the data callback.

### Mixer callback (mixer.rs:70-91)

Low panic risk. The mixer callback is now lock-free: it uses `try_pop()` on per-lane SPSC
`HeapRb` consumers with no mutex acquisitions. The previous `parking_lot::Mutex` per-lane
lock has been eliminated, removing the main theoretical panic source in this path. The
error callback only does `eprintln!` — no health flag is set, so mixer errors produce no
observable signal beyond a log line. `catch_unwind` may still be a useful safety net but
the mutex-induced panic risk is gone.

### Detection gap

If either audio thread dies (panic or otherwise), the system goes silent. There is no watchdog, no heartbeat timestamp, and no health flag on the mixer side. The capture side has partial detection via `AudioHealthSnapshot`; the mixer has none.

### Additional note

`std::sync::Mutex` wrapping `chunk_rx` (capture.rs lines 752, 757, 762, 827, 833) can poison if a thread panics while holding the guard. Consider migrating these to `parking_lot::Mutex` for consistency with the rest of the codebase and to eliminate poison risk.

## Why It Exists

The audio callbacks were implemented with the assumption that their hot paths would not panic. Since both paths are tight, well-understood loops, the risk was accepted during initial implementation.

## Suggested Cleanup Direction

- Wrap both callback bodies in `std::panic::catch_unwind(AssertUnwindSafe(...))`.
- On panic in the capture callback, set `error_flag` and `last_error` in `AudioHealthSnapshot`.
- Add an equivalent `error_flag` to the mixer so its thread death is also observable.
- Optionally add a heartbeat timestamp (updated on each callback invocation) so a watchdog can detect a stalled thread even without a panic.
- Surface audio thread death as a status event through the existing health/overlay pipeline.
- Migrate `std::sync::Mutex` on `chunk_rx` to `parking_lot::Mutex`.

Note: the mixer callback no longer acquires any mutex per frame (lock-free SPSC ring buffers
replaced the previous `parking_lot::Mutex` per-lane pattern). Mutex-related panic risk for
the mixer is eliminated; the remaining cleanup items above are for capture and detection gap.

**Critical prereq:** verify that `[profile.release]` does not set `panic = "abort"`. If it does, `catch_unwind` is a no-op and the fix must be preceded by switching to `panic = "unwind"` for the audio thread (or using a separate process boundary).

## Effort

Small: 2-3 files, approximately 50-100 lines, estimated half-day to 1 day.

## Cleanup Trigger

This debt should be addressed when audio reliability improvements are prioritized, before adding any watchdog or health-reporting features that depend on detecting audio thread death, or if a panic in either callback is observed in practice.

## Priority

Medium

## Related Docs

- [docs/arch/audio-and-ptt.md](../arch/audio-and-ptt.md)
