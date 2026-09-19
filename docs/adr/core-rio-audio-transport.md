# ADR-013: Dedicated Audio WebSocket

## Context

The Core-Rio IPC multiplexed JSON control messages and binary audio frames over
a single WebSocket on port 7200. Long-running tool execution blocked the single
read loop, delaying binary audio frame consumption and causing audio
stuttering/dropouts. The lock-free mixer mitigated but did not eliminate this
head-of-line blocking.

Additionally, a legacy `AudioResponse` JSON envelope (base64-encoded PCM) was
still accepted by the Rust inbound handler despite having zero active callers —
the live Rio path used binary frames exclusively.

## Decision

Separate audio to a dedicated WebSocket on port 7202 with dynamic port
discovery via the control handshake response (`audio_ws_port` field).
Track audio connection state independently (`rio_audio_connected`).
Remove the legacy base64 `AudioResponse` code path entirely.

## Rationale

A separate audio connection removes control-plane head-of-line blocking without
retaining an unused base64 fallback.

## Rejected alternatives

- **Prioritized single-connection read loop**: TCP ordering prevents true
  decoupling — a single long text frame blocks the read syscall regardless of
  application-layer `select!` priority — 2026-03-24.
- **WebTransport / QUIC**: Disproportionate complexity for localhost IPC between
  two processes on the same machine — 2026-03-24.

## Consequences

- Two connections to manage per Rio instance.
- Additional port (7202) to configure and document.
- `audio_ws_port` field added to the handshake protocol.
- `rio_audio_connected` flag added to runtime state.
- `base64` dependency removed from `kiki-runtime`.
- Follow-up: `isJsonBuffer()` removal from `audio-ws.ts` only if the :8080
  Runtime-Rio path is also split (not in current scope).
- Partial progress on `ws-handshake-role-enforcement` tech debt: the new :7202
  endpoint enforces `role: "rio_audio"`.

## Decision history

- 2026-03-24 — created — [PR #48](https://github.com/ryumiel/kiki/pull/48)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-013-dedicated-audio-websocket.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82befc7a50c5b0e2629ac392c0fe0383843baf)
