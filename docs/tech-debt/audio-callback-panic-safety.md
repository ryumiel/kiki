# Audio Callback Panic Safety

## Status

Accepted debt

## Affected Modules

- `crates/kiki-runtime`
- `crates/kiki-core` (AudioHealthSnapshot)

## Impact

The cpal audio capture callback pushes samples into a SPSC ring buffer without a std::panic::catch_unwind wrapper. If any code in that closure panics, the OS audio thread terminates silently. The drain thread and speech actor have no way to detect this failure — they stop receiving samples with no error signal. The existing error_flag and last_error fields in AudioHealthSnapshot cover cpal error callbacks but not panics inside the data callback.

## Why It Exists

The audio callback was implemented with the assumption that the SPSC push path would not panic. Since it is a tight, well-understood loop, the risk was accepted during initial implementation.

## Suggested Cleanup Direction

- Wrap the cpal data callback body in std::panic::catch_unwind.
- On panic, set the existing error_flag and last_error fields in AudioHealthSnapshot so downstream consumers (drain thread, speech actor, health endpoint) can detect the failure.
- Consider surfacing audio thread death as a status event through the existing health/overlay pipeline.

## Cleanup Trigger

This debt should be addressed when audio reliability improvements are prioritized, or if a panic in the capture callback is observed in practice.

## Priority

Medium

## Related Docs

- [docs/arch/audio-and-ptt.md](../arch/audio-and-ptt.md)
