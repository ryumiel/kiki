# Operational Infrastructure Maturity Roadmap

> **Status:** Complete
> **Affected areas:** `crates/kiki-core/`, `crates/kiki-runtime/`, `crates/kiki-api/`, `rio/`, `.github/workflows/`

## Goal

Bring the project's logging, network security, health reporting, and runtime observability to a
level where the system can be operated and diagnosed in production conditions without recompiling
or adding ad-hoc instrumentation.

## Why This Is A Roadmap Item

This work crossed the Rust runtime, API server, Rio, CI pipeline, and desktop surfaces. Provider
voice, telemetry expansion, and VR workflows all depend on reliable logging, health signals, and
loopback-by-default network posture.

## Current Status

Complete. Durable operational behavior is now owned by the architecture, IPC, and module docs:

- Rust and Rio runtime logging use structured, levelled output
- Core/Rio IPC and HTTP listeners default to loopback through the shared network configuration path
- non-loopback binds produce visible warnings where applicable
- IPC endpoints require the startup auth token except explicitly public health checks
- `/health` reports subsystem liveness and readiness
- dependency auditing runs in the validation path
- the VAICOM adapter's remaining listener-policy exception is tracked separately in
  [VAICOM event listener wildcard bind](../tech-debt/vaicom-event-listener-wildcard-bind.md)

## Pilot-Visible Outcomes

- failures are diagnosable from logs without recompiling
- Core/Rio network services are not exposed to the LAN by default
- operators can use `/health` and desktop readiness surfaces before a mission

## Technical Enablers

Delivered enablers now owned elsewhere:

- runtime topology and health posture in [../arch/overview.md](../arch/overview.md)
- IPC auth and Core/Rio network binding behavior in [../ipc/core-rio.md](../ipc/core-rio.md)
- Rio boundary and logging notes in [../arch/rio-boundary.md](../arch/rio-boundary.md)
- IPC auth decision record in [../adr/adr-011-ipc-auth-token.md](../adr/adr-011-ipc-auth-token.md)

## Key Risks / Unknowns

No active roadmap risks remain. Future observability or security gaps should be recorded in the
owning architecture, IPC, module, or tech-debt docs.

## Dependencies

- [../arch/overview.md](../arch/overview.md)
- [../ipc/core-rio.md](../ipc/core-rio.md)
- [../arch/rio-boundary.md](../arch/rio-boundary.md)
- [../adr/adr-011-ipc-auth-token.md](../adr/adr-011-ipc-auth-token.md)

## Exit Criteria

Complete:

- library and runtime Rust code uses structured logging conventions
- Rio uses structured logging
- Core/Rio IPC and HTTP listeners default to loopback binding
- IPC endpoints require a startup-generated auth token
- `/health` reports subsystem liveness
- CI runs dependency auditing
- non-loopback bind configuration is visible to operators

## Non-Goals

- full OpenTelemetry integration or distributed trace correlation across the voice pipeline
- a Prometheus or Grafana metrics pipeline

## Closeout Rule

No further progress should be tracked here. Update the owning architecture, IPC, module, or
tech-debt docs when operational behavior changes.
