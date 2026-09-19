# ADR-010: Workspace Logging Convention

## Context

The Kiki workspace has multiple crates producing diagnostic output through a mix
of `println!`/`eprintln!` calls and the `log` crate facade. The `tracing` crate
is declared in `kiki-dcs` but without the `log` compatibility feature, causing
`tracing::warn!` calls to be silently dropped at runtime because no
`tracing-subscriber` is registered. There is no documented convention for which
logging mechanism to use, leading to inconsistent diagnostic output that lacks
timestamps, log levels, and module paths.

## Decision

Use `log` (0.4) as the logging facade across all workspace crates. All runtime
diagnostic output must use `log::*` macros (`log::info!`, `log::warn!`,
`log::error!`, `log::debug!`, `log::trace!`), not `println!` or `eprintln!`.

The `env_logger` backend is initialized once per binary entry point via
`kiki_core::logging::init_logging()`, which formats output as
`TIMESTAMP [LEVEL] [module::path] message`.

TypeScript code in `rio/` follows the same convention through `pino` via a
single facade module at `rio/src/logging.ts`. See that module for API details.

### Tracing policy

If any crate requires `tracing` structured fields (e.g., for span context or
structured key-value pairs), it must declare
`tracing = { version = "0.1", features = ["log"] }` so events forward to
`env_logger` via the `log` facade. This prevents orphan tracing calls that are
silently dropped at runtime.

### Exemptions

The following are explicitly exempt from the `log::*` requirement:

- **`build.rs` files**: Use `println!("cargo:...")` for Cargo build-script
  directives. These are not runtime diagnostic output.
- **`#[cfg(test)]` blocks**: Test output via `println!` is acceptable for
  debugging test runs.
- **`EventLogger` fallback paths**: The `EventLogger` struct in
  `kiki-core/src/logging/event_logger.rs` uses `eprintln!` in error paths that
  fire when the logging subsystem itself may have failed. These intentionally
  bypass the log framework for resilience.

## Rationale

A single facade and backend make runtime diagnostics consistently observable
without replacing established, resilient exceptions.

## Rejected alternatives

No rejected alternatives were recorded in the source decision; this migration
does not infer any.

## Consequences

- All new code must use `log::*` macros for diagnostic output.
- Existing `println!`/`eprintln!` sites are being migrated incrementally per the
  operational-infrastructure-maturity roadmap item.
- The workspace will not adopt `tracing-subscriber` in this pass (roadmap
  non-goal). If a future roadmap item requires distributed tracing, this ADR
  should be superseded.
- Manual bracket prefixes like `[HTTP]`, `[WS]`, `[VAICOM]` are redundant once
  the log format includes module paths, and should be removed during migration.
- TypeScript migration to structured logging is complete for `rio/`.

## Decision history

- 2026-03-20 — created — [PR #29](https://github.com/ryumiel/kiki/pull/29)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-010-workspace-logging-convention.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82befc7a50c5b0e2629ac392c0fe0383843baf)
