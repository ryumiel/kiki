# Unstructured Error Types

## Status

Accepted debt

## Affected Modules

- `crates/kiki-core`
- `crates/kiki-runtime`
- `crates/kiki-dcs`
- `crates/kiki-speech`
- `crates/kiki-api`
- `rio/`

## Impact

Both Rust and TypeScript sides propagate errors as `String` or `Box<dyn Error>` rather than typed error enums. Callers cannot match on error variants and must resort to string matching, which is fragile and makes error handling coarse-grained. This makes it harder to distinguish between transient failures (retry-safe) and permanent errors (fail-fast), and prevents callers from providing meaningful recovery behavior.

## Why It Exists

The initial implementation prioritized rapid feature delivery over error taxonomy. String-based errors were the simplest approach during early prototyping and worked well enough when the system was small.

## Suggested Cleanup Direction

- Introduce thiserror enums in each Rust crate for the crate's public API surface.
- Start with kiki-core and kiki-speech where callers most need to distinguish error variants (e.g., config parse errors vs runtime failures, transient speech backend errors vs permanent model loading failures).
- On the TypeScript side, define typed error classes for the major failure categories in the Agent Service.
- Migrate incrementally — crate by crate, module by module — rather than attempting a single workspace-wide pass.

## Cleanup Trigger

This debt should be addressed when error-handling logic starts relying on string matching to make control flow decisions, or when resilience improvements (circuit breakers, retry policies) need to distinguish transient from permanent failures.

## Priority

Medium

## Related Docs

- [docs/arch/overview.md](../arch/overview.md)
- [docs/arch/agent-service-boundary.md](../arch/agent-service-boundary.md)
