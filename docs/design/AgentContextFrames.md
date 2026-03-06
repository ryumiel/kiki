# Design: Core-Produced Agent Context Frames

> **Status:** Implemented
> **Implementation:** `crates/kiki-api/src/server.rs` (SSE frames), `rio/src/core/state-client.ts`
> **Priority:** HIGH
> **Component:** crates/kiki-api/src/server.rs, rio/, contracts/

## Problem

Agent-service needs a consistent view of the world model to:

- decide what information matters for the current user utterance
- select the correct recipient/radio for `COMMS.*`
- produce reliable blocked reasons and suggestions

Duplicating DCS-BIOS/VAICOM semantics in TypeScript is fragile and tends to diverge.

## Proposal

Core emits structured, normalized context frames over SSE.

**Consumption path:**
- `GET /v1/stream` (SSE on port 7201)
- Separate from the main command WebSocket (WS:7200).
- PttChannelContext migration: `PttChannelContext` on WS:8080 continues for audio sessions, but SSE provides the full, authoritative state context for the agent.

Agent-service:

- subscribes to the Core stream
- maintains a local cache of the latest unified state
- builds LLM prompt context and chooses when to call tools

Core remains the single source of truth for:

- unit normalization
- staleness/epochs
- recipient dedupe and identity
- derived, deterministic fields used for gating

## Frame contract

Define a stream-frame union schema:

- `telemetry`: small fast lane fields for flight phase and immediate gating
- `state`: slow lane for comms state and subscribed DCS-BIOS values
- `event`: radio messages, mission lifecycle, tuning changes
- `status`: connected/stale transitions and resync signals

Each frame includes:

- `schemaVersion`
- `seq` (monotonic)
- `snapshotSeq` (baseline)
- `observedAt`
- `sourceEpoch` (per source)

## Agent-service requirements

Agent-service MUST:

- treat Core-provided fields as authoritative
- avoid re-deriving units or recipient identity
- on `resync_required`, fetch `GET /v1/state` and reset local cache

Agent-service MUST NOT:

- infer frequency units from magnitude
- assume recipients are stable without checking freshness/epoch

## Success Criteria

- Agent can route and execute `COMMS.*` using only streamed state.
- Prompt context quality improves and remains consistent with Core execution.
