# ADR-012: CORS Middleware

## Context
The HTTP API (`kiki-api`, port 7201) serves on loopback (`127.0.0.1`) with
bearer-token authentication on `/v1/*` routes. Without CORS headers, any
website open in the user's browser can send cross-origin requests to the API.
The browser has network access to localhost, so loopback binding alone does not
prevent browser-based confused deputy attacks.

When auth is disabled (development mode with no token configured), the API is
fully accessible from any local browser tab — no credential required.

## Decision
Apply `tower_http::cors::CorsLayer::new()` as the **outermost** middleware
layer on the merged HTTP router. `CorsLayer::new()` defaults to deny-all: no
allowed origins, no allowed methods, no allowed headers. This causes browsers
to block cross-origin responses client-side without changing HTTP-level behavior
for non-browser callers.

Layer ordering:
```
Request → CORS (outermost) → Auth (inner) → Handler
```

This ensures OPTIONS preflight requests are handled by the CORS layer before
auth middleware can reject them (browsers do not send credentials on preflight).

### Drivers
1. Close the remaining HIGH security finding (no CORS on HTTP API)
2. Defense in depth — CORS complements loopback binding and IPC auth tokens
3. OPTIONS preflight must bypass auth middleware
4. All legitimate callers (Rio, CLI tools) are same-origin or non-browser

## Rationale

The standard middleware provides a small, well-tested deny-all browser boundary
and keeps preflight handling ahead of authentication.

## Rejected alternatives
**Hand-rolled CORS middleware via `axum::middleware::from_fn`** — rejected.
Implementing CORS correctly requires handling preflight, simple requests,
credentialed requests, and Vary headers per the W3C spec. This is ~60-80 lines
of non-trivial HTTP spec code versus ~5 lines with `tower-http`, which is
battle-tested and already present in `Cargo.lock` transitively (via `reqwest`) —
2026-03-21.

## Consequences
- Adds `tower-http` as a direct dependency of `kiki-api` (already transitive)
- All browser cross-origin requests are blocked (no `Access-Control-Allow-Origin`)
- Non-browser callers and same-origin requests are unaffected
- `/health` remains publicly accessible (CORS does not reject at HTTP level)
- If a legitimate browser consumer is ever needed, specific origins can be added
  to the `CorsLayer` configuration

## Decision history

- 2026-03-21 — created — [PR #38](https://github.com/ryumiel/kiki/pull/38)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-012-cors-middleware.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82befc7a50c5b0e2629ac392c0fe0383843baf)
