# VR Health Freshness Gap

## Affected Modules

- `crates/kiki-vr/`
- `crates/kiki-desktop/src/commands/vr.rs`
- `desktop/src/components/views/`

## Impact

VR diagnostics can label historical producer activity as Active indefinitely. Launch readiness
counts unknown consumer liveness as passing, so its aggregate can imply verified health without
current producer or consumer evidence. Cached status has no freshness metadata.

## Why It Exists

The bridge records payload receipt rather than successful publication or current liveness.
Protocol v4 intentionally separates consumer observation from acquisition correctness, but the
health presentation still reduces historical and unavailable observations to booleans.

## Suggested Cleanup Direction

Define activity, publication, freshness, and unknown-state semantics. Update the cache and desktop
presentation together, with explicit readiness behavior for unavailable observations. Preserve
protocol v4 acquisition correctness independently of diagnostic liveness.

## Cleanup Trigger

Before using VR health as a launch qualification signal or expanding its readiness checks.

## Priority

Medium

## Related Docs

- [Implementation follow-up #267](https://github.com/ryumiel/kiki/issues/267)
- [VR system](../arch/vr-system.md)
- [VR shared-memory protocol](../ipc/vr-overlay-shmem.md)
