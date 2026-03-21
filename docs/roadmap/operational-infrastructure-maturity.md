# Operational Infrastructure Maturity Roadmap

> **Status:** Complete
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

**Logging** is complete: `init_logging()` includes timestamps, levels, and module paths. The Agent
Service (rio/) uses structured pino logging throughout. Workspace-wide Rust logging migration
(Waves 1-2, PRs #29-30) and TypeScript migration (Wave 3, PR #31) are done.

**Network binding** is complete: all listeners default to `127.0.0.1` via `CORE_BIND_ADDR`, with
visible log warnings on non-loopback (PRs #29, #32).

**CI auditing** is complete: `cargo audit` and `npm audit` run in CI (PR #33).

**IPC authentication** is complete: all IPC endpoints require a startup-generated auth token
(`KIKI_IPC_TOKEN`), except `/health`. See [ADR-011](../adr/adr-011-ipc-auth-token.md).

**Health endpoint** is complete: `/health` reports subsystem liveness including DCS-BIOS, DCS Lua,
VAICOM State, VAICOM Events, and Agent connectivity with real-time staleness detection and a
computed `ready` boolean for pre-mission readiness checks.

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
