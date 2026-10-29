# Knowledge Hub

Repository-authored integration knowledge about external systems that Kiki does
not own. This bucket is reserved for field-proven notes, operating
constraints, pitfalls, and usage guidance for systems such as DCS, DCS-BIOS,
and VAICOM when that knowledge is useful locally but is not the canonical
source of truth for architecture, specs, ADRs, or contracts.

These notes complement the canonical docs in `docs/arch/`, `docs/ipc/`,
`docs/adr/`, and `contracts/`. If a document becomes the canonical answer to
system shape, intended behavior, or a durable decision, move it into
`docs/arch/`, `docs/specs/`, `docs/adr/`, or a module-local doc instead.

Do not use this bucket as a generic appendix or implementation-notes sink.
Route narrow tricky internal topics to module docs or [../arch/overview.md](../arch/overview.md),
route harness or environment assumptions to [../harness/external-harness-boundary.md](../harness/external-harness-boundary.md),
distill durable architecture or decision evidence into owned docs, and delete
stale investigations once their important result has been merged upward.
Copied upstream or vendor reference material lives in
[references/README.md](references/README.md), labeled as copied, so we do
not mix Kiki-authored integration guidance with external reference snapshots.

## Current Docs

| Doc | What it covers |
|-----|---------------|
| [Interpreting DCS-BIOS cockpit outputs](dcs-bios-interpretation-workflow.md) | Reusable source tracing, geometry, counter reconstruction and promotion checks; limits of transfer to another aircraft |
| [F-14B cockpit evidence data](f14-gauge-evidence.json) | Structured investigation, validation and geometry provenance joined to runtime mappings by stable IDs; not runtime-loaded |
| [F-14B cockpit reading evidence](f14-gauge-reconstruction.md) | Installed source compatibility, per-instrument coverage and calibration limits |
| [DCS Lua Script API Guide](dcs-lua-api.md) | Kiki-owned guide to DCS mission, hook, export, and cockpit/UI Lua APIs, including return shapes and Kiki-used `Lo*` calls |
| [VAICOM & DCS Integration](vaicom-and-dcs.md) | VAICOM PRO protocol, state assembly, radio gating, DCS-BIOS telemetry |
| [VAICOM Debugging Case Studies](vaicom-debugging-case-studies.md) | Protocol debugging investigations, relay-chain failures, and diagnostic patterns |
| [Jester RIO](jester-rio.md) | Jester command sequences, intent matching, state awareness, AIRIO integration |

## Canonical references

- Repository index / "Where is X?": [MAP.md](../../MAP.md)
- Setup, run, verification, troubleshooting: [docs/getting-started.md](../getting-started.md)
- System architecture and current-vs-legacy transport: [docs/arch/overview.md](../arch/overview.md)
- IPC docs and contract entry points: [docs/ipc/README.md](../ipc/README.md)
- Authoritative schemas and data contracts: [contracts/](../../contracts/)
- Harness and environment boundary: [docs/harness/external-harness-boundary.md](../harness/external-harness-boundary.md)

## Related Docs

- [Architecture Overview](../arch/overview.md)
- [Getting Started](../getting-started.md)
- [VAICOM Adapter](../../crates/kiki-dcs/src/vaicom/README.md)
- [DCS-BIOS Adapter](../../crates/kiki-dcs/src/dcs_bios/README.md)
- [Copied References](references/README.md)
- [Core-Rio IPC](../ipc/core-rio.md)
- [VR Overlay SHM](../ipc/vr-overlay-shmem.md)
- [Roadmap](../roadmap/README.md)
- [Documentation Standard](../guidelines/documentation-standard.md)
