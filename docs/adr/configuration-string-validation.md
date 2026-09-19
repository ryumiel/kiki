# ADR-017: ValidatedString FieldSpec Variant

## Context

The config registry uses `FieldSpec` variants (`String`, `Float`, `Bool`, `Int`, `Enum`) to validate values at the CLI/UI boundary. Several keys were registered as `FieldSpec::String` despite having strict runtime format requirements — `core.bind-addr` must be a valid IPv4 literal (parsed via `Ipv4Addr::from_str`), and `core.ws-url` must be a WebSocket URL (parsed via `url::Url::parse`). Invalid values passed CLI validation silently and failed at listener startup.

PR #135 added a reader-layer fallback (`parse_bind_host`) as an immediate fix, but the durable solution is to reject invalid values at entry time.

## Decision

### `ValidatedString { kind: StringKind }` variant

A new `FieldSpec::ValidatedString { kind: StringKind }` variant carries a `StringKind` discriminant that selects the parser used at validation time:

- `StringKind::Ipv4Addr` — `std::net::Ipv4Addr::from_str`. Rejects hostnames, IPv6 literals, and blanks. This enforces the IPv4-only contract documented in `docs/getting-started.md`.
- `StringKind::WsUrl` — `url::Url::parse` + scheme ∈ {`ws`, `wss`}. Rejects non-URL strings and wrong schemes.

### Two-layer validation model

The CLI/UI layer (`validate_against_spec`) is the strict entry gate. The reader layer (`parse_bind_host`, `parse_port`) provides defense-in-depth because values can arrive via `.env` or process env without CLI validation. Both layers remain; neither is redundant.

### Extending `StringKind`

Add a new variant when:
1. A config value has a strict format that the runtime parses unconditionally.
2. An invalid value would cause a startup failure, panic, or silent misconfiguration.
3. The format is syntactically checkable at entry time (no runtime dependencies like file existence).

Keep `FieldSpec::String` when the value is inherently dynamic (device names, model IDs, API tokens) or when validation requires runtime state.

### IPv4-only scope

Kiki does not support IPv6. All listeners use `format!("{host}:{port}")`, which produces an unparseable socket string for IPv6 literals. `StringKind::Ipv4Addr` codifies this constraint. IPv6 support, if ever needed, requires a new `StringKind` variant and downstream changes to the bind-address formatter.

## Rationale

Entry-time validation rejects malformed configuration before it can reach
runtime startup while retaining the reader's defense in depth.

## Rejected alternatives

No rejected alternatives were recorded in the source decision; this migration
does not infer any.

## Consequences

- `core.bind-addr` and `core.ws-url` reject invalid values at CLI/UI entry time.
- `type_label()` returns per-kind labels (`"ipv4"`, `"ws-url"`) instead of a generic `"string"` — the desktop settings panel gets meaningful type metadata at no code cost.
- New exhaustive-match arms are required in `validate_against_spec`, `type_label`, `settings_accessor`, `settings_binding`, and the desktop type-label test whenever a `FieldSpec` variant is added. The compiler enforces this.
- The `url` crate is promoted to a workspace dependency for `WsUrl` validation.

## Decision history

- 2026-04-19 — created — [PR #176](https://github.com/ryumiel/kiki/pull/176)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-017-validated-string-fieldspec.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82bef68a8e57112a27f57d03383cf21157bd66)
