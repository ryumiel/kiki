# ADR-011: IPC Auth Token

## Context
At adoption, the IPC surface spanned four servers across two runtimes: Rust
Core command and HTTP surfaces, plus Rio's since-retired inbound listener and
PCM input. None required authentication. All listeners default to loopback
binding, which provides network isolation. However, when
`CORE_BIND_ADDR` is set to a non-loopback address (a supported configuration),
every endpoint is exposed unauthenticated to the LAN. Even on loopback, any
local process can connect without proving it belongs to the Kiki session.

The Operational Infrastructure Maturity roadmap requires a startup-generated
auth token for IPC endpoints as the final exit criterion.

## Decision
The Core generates a 32-byte cryptographically random token at startup using
`rand::thread_rng()` (backed by `OsRng`). The token is:

- Written to `<data_dir>/ipc-token` for file-based distribution
- Overridable via `KIKI_IPC_TOKEN` env var for testing and manual operation
- Passed to all server tasks as `Option<Arc<str>>` (None = auth disabled)

**HTTP endpoints** (port 7201) require `Authorization: Bearer <token>` on all
`/v1/*` routes. `/health` is exempt (readiness probe). Unauthorized requests
receive a 401 JSON error with code `AUTH_REQUIRED`.

**Core command WebSocket endpoint** (port 7200) validates `auth_token` in the existing
`RioEnvelope::Handshake` message (additive optional field, client-to-server
only). The server handshake does not include the token. On invalid or missing
tokens, the Core sends a `RioEnvelope::Shutdown { reason: "auth_failed" }`
application envelope followed by a graceful WebSocket Close frame, and Rio
keeps retrying (to cover the startup race where Rio is launched before Core
writes the token file). See [docs/ipc/core-rio.md](../ipc/core-rio.md)
§"Graceful Shutdown Envelope" for the full reason vocabulary.

**Core audio WebSocket** (port 7202) validates `auth_token` in its initial
`rio_audio` handshake.

**Rio PCM input WebSocket** (port 8080) accepts the token as a
`?token=<value>` query parameter on WS upgrade. It is outside the Core-Rio
IPC boundary.

Token comparison uses `subtle::ConstantTimeEq` to prevent timing side-channels.

### Drivers
1. Startup sequence must not change (Core first, then rio, then desktop)
2. Test infrastructure must remain simple (auth is injectable/optional)
3. Wire format changes must be additive (backward-compatible handshake)

## Rationale

A startup-generated token provides defense in depth for loopback and
LAN-exposed IPC while retaining an injectable test path.

## Rejected alternatives

- **Pull-based token endpoint**: Rejected because an unauthenticated endpoint
  defeats the purpose when `CORE_BIND_ADDR` is non-loopback — 2026-03-21.
- **Nonce challenge protocol**: Rejected as disproportionate complexity for the
  local-machine defense-in-depth threat model — 2026-03-21.
- **mTLS**: Out of scope; separate concern with higher infrastructure cost — 2026-03-21.

## Consequences
- New file artifact (`ipc-token`) that must be cleaned up on shutdown
- All IPC consumers updated to include the token
- Tests that create servers directly pass `None` for the token (no auth check)
- On Windows, token file relies on NTFS user isolation rather than explicit ACLs;
  for LAN-exposed deployments, TLS should be evaluated separately
- Future token rotation would require a new mechanism (out of scope)

## Decision history

- 2026-03-21 — created — [PR #35](https://github.com/ryumiel/kiki/pull/35)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — Retired Rio's unused inbound listener and its endpoint
  configuration — it had no production callers while the authenticated outbound
  Core connection carried control traffic — [commit 98fcdc89c97f73785ae3f258a1b68f9de2866e55](https://github.com/ryumiel/kiki/commit/98fcdc89c97f73785ae3f258a1b68f9de2866e55)
- 2026-09-19 — renamed from `adr-011-ipc-auth-token.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82bef68a8e57112a27f57d03383cf21157bd66)
