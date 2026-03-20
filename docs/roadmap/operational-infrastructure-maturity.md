# Operational Infrastructure Maturity Roadmap

> **Status:** Planned
> **Affected areas:** `crates/kiki-core/`, `crates/kiki-runtime/`, `crates/kiki-api/`, `rio/`, `.github/workflows/`

## Goal

Bring the project's logging, network security, health reporting, and runtime observability to a
level where the system can be operated and diagnosed in production conditions without recompiling
or adding ad-hoc instrumentation.

## Why This Is A Roadmap Item

This work is cross-cutting across the Rust runtime, API server, Agent Service, CI pipeline, and
desktop surfaces. It is roadmap-level rather than issue-level because no single area owns it and
because other active roadmap work — including the provider voice path and any future telemetry
expansion — depends on being able to observe and debug the system under real conditions. Without
durable structured logging, reliable health signals, and loopback-by-default network bindings, the
operational posture of a running Kiki instance remains too opaque to validate or support.

## Current Status

Logging coverage in the Rust codebase is uneven: the majority of diagnostic output still uses
`println!` and `eprintln!` rather than `log::*` or `tracing`, and the `init_logging()` setup
currently strips timestamps and log levels from output. The `tracing` crate appears in only two
files and has no `tracing_subscriber` initialization, so structured log output is not available in
practice. On the TypeScript side, the Agent Service uses raw `console.*` calls with ad-hoc bracket
prefixes rather than a structured logging library.

Network binding posture is now consistent: the Rust Core and both Node WebSocket servers (Agent WS,
Audio WS) default to `127.0.0.1` via `CORE_BIND_ADDR`, and configuring a non-loopback address
produces a visible log warning on both sides. No IPC endpoint currently requires authentication.

The `/health` endpoint reports only status and version. It does not reflect subsystem liveness such
as DCS-BIOS connectivity, speech engine state, or agent process health. Runtime metrics exposed
through `/v1/debug/metrics` cover only uptime, revision, and agent connection state. Dependency
auditing is not part of the CI pipeline.

## Pilot-Visible Outcomes

When this roadmap item closes:

- failures are diagnosable from log output alone, without recompiling or inserting print statements
- network services are not exposed to the local area network by default
- the `/health` endpoint reflects real subsystem state, giving operators a reliable pre-mission
  readiness signal for DCS-BIOS connectivity, the speech engine, and the agent process
- operators can verify the system is working correctly before a mission begins

## Technical Enablers

- migration of library and runtime Rust code from `println!`/`eprintln!` to `log::*` or `tracing`,
  with CLI tools remaining exempt
- log output that includes timestamp, level, and module path
- adoption of a structured logging library in the Agent Service (rio/)
- all Node WebSocket listeners defaulting to loopback binding
- a lightweight shared-secret auth token generated at startup and required by IPC endpoints
- `/health` enriched with subsystem liveness derived from `WorldModel.sources` and agent connection
  state
- `cargo audit` and `npm audit` added to CI
- a visible warning when `CORE_BIND_ADDR` is set to a non-loopback address

## Key Risks / Unknowns

- the println! migration touches hundreds of call sites and must not introduce regressions in tools
  whose output is consumed programmatically or by the user directly at the CLI
- the startup-generated auth token adds IPC coordination complexity and must not break the
  desktop-to-core-to-agent startup sequence
- structured logging adoption in rio/ must preserve the existing `KIKI_DEBUG` gating behavior
  without introducing silent log suppression

## Dependencies

- [../arch/overview.md](../arch/overview.md)
- [../ipc/core-agent.md](../ipc/core-agent.md)
- [../arch/agent-service-boundary.md](../arch/agent-service-boundary.md)

## Exit Criteria

- library and runtime Rust code uses `log::*` or `tracing` exclusively; CLI tools are explicitly
  exempt and documented as such
- log output includes timestamp, level, and module path in all runtime contexts
- the Agent Service uses a structured logging library throughout
- all network listeners default to loopback binding
- IPC endpoints require a startup-generated auth token
- `/health` reports subsystem liveness
- CI runs `cargo audit` and `npm audit`
- configuring a non-loopback bind address produces a visible log warning

## Non-Goals

- full OpenTelemetry integration or distributed trace correlation across the voice pipeline
- replacing `env_logger` with a full `tracing-subscriber` stack in this pass
- a Prometheus or Grafana metrics pipeline

## Closeout Rule

When this roadmap item is complete, move durable logging conventions, network security posture, and
health contract definitions into [../arch/overview.md](../arch/overview.md) and the relevant module
docs, then delete or reduce this file so it no longer carries implementation detail.
