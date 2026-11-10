# kiki-api

## Purpose

`kiki-api` owns the reusable HTTP/SSE surface around the unified world model and the separate local Integration administration adapter. It exposes typed state shaping, stream broadcasting, subscription-delta handling, and the `ApiRuntime` trait that the runtime layer implements.

This crate exists so the host runtime can offer a stable API boundary without mixing HTTP/SSE code into the desktop shell.

## Public API And Entry Points

- `integration_admin/` — schema/profile-driven common local administration, domain owner injection, serialized projections, macOS private endpoints and the client subscription coordinator. See the [administration protocol](../../docs/ipc/integration-admin.md#common-adapter-and-reproducible-macos-proof) for owner obligations, supported scope and actual subprocess verification.
- `server.rs` — `run_http_server()`, `build_unified_state()`, and `build_unified_state_typed()`.
- `stream.rs` — `StreamBroadcaster`, `sse_response()`, `ReplayPlan`, and `StreamFrame`.
- `subscriptions.rs` — per-client DCS-BIOS delta subscriptions and payload shaping via typed `SubscriptionError` failures.
- `world_model/` — `WorldModel`, `RadioContext`, and `ToolValidationContext` used by the API layer.
- `runtime_trait.rs` — `ApiRuntime`, the narrow trait surface the host runtime must implement.
- `mission_query.rs` — private bounded mission excerpts and opaque cursor store;
  `world_model/mission_reference.rs` reconciles reference authorization/content
  independently of cockpit seat validity. See [mission query IPC](../../docs/ipc/core-rio.md#mission-reference-queries).

## Boundaries And Constraints

- `kiki-api` depends on `kiki-core` for contracts, capability resolution, validation types, and domain DTOs (telemetry snapshots, comms types, `BiosMemorySource`, and the control catalog boundary).
- The HTTP server binds to `core.bind-addr:core.http-port` (defaults `127.0.0.1:7201`); bind failure disables the server instead of crashing the host runtime.
- SSE delivery is intentionally bounded: up to 8 active clients, a 1024-frame replay ring buffer, and telemetry coalescing at 250 ms.
- DCS-BIOS delta subscriptions are validated against the runtime-supplied Core catalog and capped per client by [the subscription manager](src/subscriptions.rs). The DCS adapter supplies fixed F-14B controls, or an empty catalog if loading is unavailable; dynamic aircraft selection remains [existing debt](../../docs/tech-debt/hardcoded-aircraft-and-json-path.md).
- Public API failures in this crate use typed errors rather than `Result<_, String>`; the HTTP and SSE layers convert those errors to wire or presentation responses only at the boundary.

The administration domain owner is a typed composition boundary: it receives only
schema-admitted `Request` values and returns `DomainReply` payloads that the
transport validates again. It retains resource validation, persistence,
application and lease cleanup custody. Credential values stay native. This
library does not choose product roles, expose arbitrary invokes, or automatically
replay unconfirmed effects. The development peer uses a typed `ExitCode` process
boundary; it has no reusable error-erasure API.

## Quickstart

```powershell
cargo build -p kiki-api
cargo test -p kiki-api
```

## Related Docs

- [contracts/unified-state.schema.json](../../contracts/unified-state.schema.json)
- [contracts/stream-frame.schema.json](../../contracts/stream-frame.schema.json)
- [docs/arch/overview.md](../../docs/arch/overview.md)
- [docs/arch/unified-dcs-data-plane.md](../../docs/arch/unified-dcs-data-plane.md)
