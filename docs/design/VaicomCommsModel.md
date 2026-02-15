# Design: VAICOM Comms Model (Radios, Recipients, Events)

> **Status:** Accepted
> **Priority:** HIGH
> **Component:** src/adapters/vaicom, src/runtime.rs, contracts/

## Problem

VAICOM provides the comms world model required for routing `COMMS.*` intents:

- player radios
- available recipients by category
- mission metadata (briefing, theatre)
- radio message events

Today, these are parsed but not surfaced as a unified state for the agent, and unit/freshness semantics can leak downstream.

## VAICOM transport

- Commands: UDP `33491`
- State chunks: UDP `33492`
- Events: UDP `44111`

## State chunks (1-11)

We parse these in `src/adapters/vaicom/chunks.rs` and assemble into `VaicomState` in `src/adapters/vaicom/state.rs`.

High value fields:

- Chunk 1: DCS version, theatre, mission type, options
- Chunk 2: player callsign/unit id/coalition, airborne, radios[]
- Chunk 3: mission title/briefing/details
- Chunks 4-8: recipients registry by category (ATC and Allies are batched)
- Chunk 10: Tomcat/RIO state and position (useful for seat/role gating)

## Mission lifecycle beacons

VAICOM also emits plain-text beacons on the state channel:

- `missiondata.update.beacon.lock` (mission start)
- `missiondata.update.beacon.unlock` (mission end)

These should be modeled as `event` frames and also update `status` and the comms world model.

## Events (radio messages)

Port `44111` emits JSON messages. We currently parse into:

- `RadioEvent` (`src/adapters/vaicom/protocol.rs`)

The unified data plane should forward these as `event` frames including:

- text
- sender unit id
- receiver unit id
- event id
- observedAt

## Frequency normalization

Important: VAICOM exposes frequencies in Hz (e.g., 242000000.0).

Rules:

- MHz everywhere — store as f64 MHz internally and in API. Normalization from Hz wire format handled at WorldModel boundary via `normalize_freq_to_mhz()`.
- Add note: "Wire format from VAICOM is Hz (e.g., 242000000.0). This is normalized to MHz at ingestion into WorldModel."
- never label Hz as MHz

## Recipient identity and dedupe

Recipients should be keyed by stable ID:

- primary: `id_` (unit id)
- secondary: category + callsign

Deduping is required because chunk batching and update timing can duplicate entries.

## Freshness and epochs

- VAICOM state is "fresh" if a full update arrives within a threshold (e.g., 2s)
- events are "fresh" independently
- epoch increments on reconnect/reset; when epoch changes, clients resync comms state

## Success Criteria

- Agent sees stable comms state (mission/radios/recipients) with clear freshness.
- Mission start/end is surfaced explicitly.
- Frequencies are unambiguous.
