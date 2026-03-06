# Core Architecture

## Data Flow
Telemetry data enters the core via various adapters (DCS-BIOS UDP, DCS Lua TCP, VAICOM UDP). This data is ingested by the `WorldModel`, which reconciles multiple sources into a single consistent state.

```
Adapters (BIOS, Lua, VAICOM) -> WorldModel -> ContextSnapshotV2 -> IPC Consumers
```

## Key Decisions
- **Two-Lane Model**: Separation of high-speed deterministic local logic (Core) from high-latency AI logic (Agent Service).
- **V2 Migration**: Move to `ContextSnapshotV2` for structured, multi-source telemetry with explicit priority rules.
- **Lane-Based Audio**: Fixed lanes (Agent, SFX, System) to prevent sound source starvation and simplify volume management.

## Non-obvious Constraints
- **Lock Contention**: The `WorldModel` is often accessed via `Arc<RwLock>`, so long-held write locks must be avoided to prevent starving readers (like the UI or Agent Service).
- **Audio Callback**: The `cpal` callback must never block or perform heavy allocations.

## Failure Modes & Observability
- **Stale Telemetry**: Each source in `UnifiedState` has a `stale` flag and `lastSeenAt` timestamp.
- **Port Conflicts**: Core defaults to ports 7200 (WS), 7201 (HTTP), and 5010 (UDP).
