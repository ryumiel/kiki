# No Cargo Release Profiles

## Status

Accepted debt

## Affected Modules

- Root `Cargo.toml`
- All 11 workspace crates (release binary size and runtime performance)

## Impact

Release builds use Cargo defaults: no LTO, `codegen-units = 16`, no symbol stripping. This means larger binaries and missed cross-crate optimization opportunities. The audio resampler, VR compositor, and DCS-BIOS parser would all benefit from LTO inlining across crate boundaries.

## Why It Exists

The project focused on correctness and feature development first. Release profile tuning was deferred because dev builds were the primary usage mode during early development.

## Suggested Cleanup Direction

Add to root `Cargo.toml`:

```toml
[profile.release]
lto = "thin"
codegen-units = 1
strip = "symbols"

[profile.dev]
opt-level = 1
```

`lto = "thin"` is the recommended balance — `"fat"` LTO adds significant compile time for marginal gains. `opt-level = 1` for dev gives moderate optimization (improves audio and render performance during development) without the full compile time cost of `opt-level = 2`.

## Cleanup Trigger

Before any release or distribution of binaries to users. Also worth addressing if audio or VR performance becomes an issue during development.

## Priority

Medium

## Related Docs

- [docs/roadmap/ci-and-contract-confidence.md](../roadmap/ci-and-contract-confidence.md)
