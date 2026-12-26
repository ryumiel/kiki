# Design: VAICOM Comms Model (Radios, Recipients, Events)

> **Status:** Implemented
> **Implementation:** `crates/kiki-dcs/src/vaicom/` (protocol, state, recipients, events), `crates/kiki-runtime/src/runtime/vaicom_task.rs`
> **Priority:** HIGH
> **Component:** crates/kiki-dcs/src/vaicom, crates/kiki-runtime/src/runtime/vaicom_task.rs, crates/kiki-api/src/stream.rs, contracts/

## Problem

VAICOM provides the comms world model required for routing `COMMS.*` intents:

- player radios
- available recipients by category
- mission metadata (briefing, theatre)
- radio message events

Today, these are normalized into the unified comms state and companion stream events, but the VAICOM-specific ingestion rules still need a dedicated note so unit, freshness, and dedupe semantics do not drift downstream.

This companion document owns the VAICOM-specific comms lane and normalization rules. The cross-source publication boundary and snapshot or stream semantics remain canonical in [unified-dcs-data-plane.md](unified-dcs-data-plane.md).

## VAICOM transport

- Commands: UDP `33491`
- State chunks: UDP `33492`
- Events: UDP `44111`

## State chunks (1-11)

We parse these in `crates/kiki-dcs/src/vaicom/chunks.rs` and assemble into `VaicomState` in `crates/kiki-dcs/src/vaicom/state.rs`.

High value fields:

- Chunk 1: DCS version, theatre, mission type, options
- Chunk 2: player callsign/unit id/coalition, airborne, radios[]
- Chunk 3: mission title/briefing/details
- Chunks 4-8: recipients registry by category (ATC and Allies are batched)
- Chunk 10: Tomcat/RIO state and position (useful for seat/role gating)

## Mission lifecycle beacons

Observed occurrence identity is owned by `kiki-core::mission_context` and the
runtime reducer in `runtime/context_task.rs`, consuming the admitted Export bridge
events delivered by `kiki-dcs::producer`. The legacy beacons and
`detect_new_mission` remain compatibility notifications; they cannot mint a
confirmed occurrence. The [Core–Rio lifecycle protocol](../ipc/core-rio.md#observed-mission-context)
defines mission/player fences and current publication.

After bridge authority is established, unassociated legacy state/event callbacks
cannot refill the qualified current view. Associated panel state refreshes player
radios and recipients. Core requires a current producer/player context and fresh
associated panel state for communications, Jester commands and device actions.
The manager preserves caller bindings and binds unbound actions to the current
player before any refresh. The client checks that binding at each datagram
write, so a bridge observation can stop dispatch before the model processes
the transition. Legacy UDP snapshots cannot authorize actions.
Player changes retain mission-wide
transcripts, with prior-seat audience remaining uncertain. Private mission
transcripts survive observed source loss/reconnect; the bounded radio ledger and
query surfaces are owned by `kiki-core::transcript::radio`. WorldModel retains one
ledger across observed mission transitions and serializes capture, replay/query
snapshots and radio-event publication with the existing context reducer lock.
The [radio history protocol](../ipc/core-rio.md#captured-radio-history-and-replay)
owns lookup, handoff, retention and coverage behavior.

Compatibility transcript recovery preserves the surviving FIFO slots in their
original admission order, including their original speaker and timestamp fields.
Private capture references replace archived radio text and resolve only exact
same-mission records still available in the bounded ledger. Unavailable radio
slots disappear without backfilling previously evicted entries. Timestamps never
determine recovery order: they may precede model-lock admission. Archived radio
references are pruned after each capture and before withdrawal; existing nonradio
history retention is unchanged.

Panel deduplication remains at issued-registration admission, using producer,
stream and capture sequence rather than the repeatable upstream event ID.
Runtime forwards admitted capture-gap notifications into sticky ledger coverage.
Registration revocation also marks coverage incomplete: a panel close or overflow
can lose pending captures while the Core owner connection remains healthy. A new
registration's sequence restart does not erase that qualification. Since issued
registrations do not declare payload kinds, this loss marker is conservative.
Each accepted message gets a unique Core record ID. Session-associated captures
with no original-seat proof remain mission-wide records with null player revision
and unknown audience, even after seat/slot changes. Legacy unassociated callbacks
remain unknown and are never promoted into a mission by a later handshake.

The current radio payload exposes communicator numbers without authoritative
unit mapping or labels. Nonzero values become producer-namespaced communicator
IDs; zero stays unknown. Core does not fill audience from the current cockpit,
infer flight membership or interpret an ID as an aircraft unit. An opaque native
callback delivered to a current registration may lack its original creation-time
or seat evidence. Confirmed association means observed-session capture, not
perfect native-origin attribution. Captured final text does not prove audio was
played, completed or heard.

VAICOM also emits plain-text beacons on the state channel:

- `missiondata.update.beacon.lock` (mission start)
- `missiondata.update.beacon.unlock` (mission end)

The listener queues complete legacy snapshots and mission beacons in arrival
order. A beacon discards any partial snapshot. An explicit boundary
retires the legacy roster observation. If a snapshot reveals a new mission
without an explicit start, the manager publishes the start immediately before
the snapshot. A qualified producer retains ownership across legacy beacons.

## Events (radio messages)

Port `44111` emits JSON messages. The relay logic lives in `RadioCommandDialogsPanel.lua`, not the export script. The relay address defaults to `127.0.0.1` but can be overridden via the `plugins.VAICOM.VAICOMClientIP` DCS option.

We parse these into `RadioEvent` (`crates/kiki-dcs/src/vaicom/protocol.rs`).

The panel sends the radio text, sender and receiver on message start. Message
completion is handled locally by the panel.

### Enriched Fields

In addition to base fields, we now capture:

- `eventkey`: The internal DCS message name (e.g., `wMsgLeaderInbound`).
- `parameters`: Lua table containing message-specific data (speed, altitude, etc.).
- `speech`: Contextual data about the voice clip being played.
- `fsm`: The current state of the Radio Command FSM (Finite State Machine).

The unified data plane forwards these as `event` frames, including `radio_message` payloads on the stream surface.

> **Future Note**: While VAICOM provides excellent coverage, we plan to implement custom DCS Lua scripts to fill gaps in telemetry and event capture that VAICOM does not expose.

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

- Core uses the World Model's five-second VAICOM state threshold. The manager
  polls every two seconds and can request a refresh while actions are blocked.
- events are "fresh" independently
- epoch increments on reconnect/reset; when epoch changes, clients resync comms state

## Success Criteria

- Agent sees stable comms state (mission/radios/recipients) with clear freshness.
- Mission start/end is surfaced explicitly.
- Frequencies are unambiguous.
