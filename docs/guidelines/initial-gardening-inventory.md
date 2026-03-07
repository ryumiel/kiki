# Initial Gardening Inventory

**Status:** Initial pass completed for root navigation and canonical doc buckets on 2026-03-07. Follow-up filename normalization, runtime breadcrumb updates, durable-decision promotions, initial `.context` cleanup, the first design-to-architecture promotions, the borderline `.context` review, and the first major-module breadcrumb coverage pass under `crates/` were also applied on 2026-03-07. A narrow AFDS 5.12 follow-up on 2026-03-07 kept `crates/kiki-api` and `crates/kiki-tools` at README-only crate breadcrumbs, with crate-level architecture and tests docs still deferred. A supporting-doc follow-up on 2026-03-07 renamed the knowledge hub to `docs/knowledge/README.md` and recorded file-level keep versus deferred-refresh decisions across the knowledge bucket. A targeted stale-path refresh pass on 2026-03-07 updated the remaining knowledge docs to current `crates/`, `desktop/`, and `scripts/dcs/` paths. A launcher-guidance cleanup follow-up on 2026-03-07 disbanded `docs/launcher/`, deleted the stale `docs/jarvis-launcher.md` shim, and moved the legacy monolith into `docs/archive/`.

**Purpose:** Capture the target structure, the first round of document classification, and the cleanup that is intentionally deferred after the initial AFDS migration pass.

## Target Structure

- root: `AGENTS.md`, `MAP.md`, `README.md`
- `docs/arch/` for system architecture and boundaries
- `docs/adr/` for accepted decisions
- `docs/ipc/` for protocol narratives and examples
- `docs/specs/` for domain and feature behavior
- `docs/design/` for feature design docs and implementation notes
- `docs/guidelines/` for stable repo guidance
- `docs/roadmap/` for milestone-level direction
- `docs/tech-debt/` for structural debt
- `docs/harness/` for external orchestration assumptions
- `docs/archive/` for historical docs
- `contracts/` for authoritative interfaces
- `.context/` for narrowly scoped deep dives
- module-local `README.md`, `architecture.md`, and tests breadcrumbs under major crates when complexity justifies them

## Classified Documents

| Path / bucket | Current role | Action | Destination | Notes |
|---------------|--------------|--------|-------------|-------|
| `AGENTS.md` | Canonical agent entry point | Rewrite and keep | `AGENTS.md` | Reduced to a navigator. |
| `MAP.md` | Canonical discovery index | Rewrite and keep | `MAP.md` | Reduced to a high-value question map. |
| `docs/README.md` | Docs-area hub | Rewrite and keep | `docs/README.md` | Now points to canonical buckets instead of acting as a second root index. |
| `docs/jarvis-launcher.md` | Legacy launcher navigation shim | Delete | deleted | Removed because the product name is stale and the file only duplicated navigation now owned by `desktop/README.md` plus canonical docs. |
| `docs/launcher/` | Secondary launcher docs bucket | Merge + delete | `desktop/README.md` + `crates/kiki-desktop/src/README.md` + `crates/kiki-runtime/README.md` + `docs/getting-started.md` + `docs/ipc/launcher-agent-audio.md` | Disbanded because the bucket duplicated module-local ownership and cross-linked existing canonical runbook and troubleshooting docs instead of owning unique durable truth. |
| `docs/arch/overview.md` | System architecture | Keep | `docs/arch/overview.md` | Remains the canonical system-shape document. |
| `docs/arch/agent-service-boundary.md` | Architecture boundary | Keep | `docs/arch/agent-service-boundary.md` | Remains the canonical Core vs Agent split. |
| `docs/arch/adr-005-headless-core-mode.md` | ADR stored in the wrong bucket | Move | `docs/adr/adr-005-headless-core-mode.md` | Accepted decision. |
| `docs/design/adr-channel-assignment-rules.md` | ADR stored in the design bucket | Move + rename | `docs/adr/adr-006-channel-assignment-rules.md` | Accepted decision with a stable ADR id. |
| `docs/roadmap/README.md` | Milestone roadmap mixed with an accepted limitation | Trim and keep | `docs/roadmap/README.md` + `docs/tech-debt/` | The SHM consumer gap moved into explicit tech debt. |
| `docs/design/` | Feature design notes | Keep and normalize | `docs/design/` | Active docs now use lowercase kebab-case filenames; durable decisions live in `docs/adr/`, stable data-plane architecture has been promoted to `docs/arch/`, and implementation-specific companions remain in `docs/design/`. |
| `docs/design/intent-routing-and-radio-gating.md` | Durable routing and gating decision | Move + promote | `docs/adr/adr-007-intent-routing-radio-gating.md` | Appendix remains in `docs/design/`. |
| `docs/design/dcs-data-source-investigation.md` | Durable source-selection decision | Move + promote | `docs/adr/adr-008-dcs-source-selection.md` | Appendix and implementation design remain in `docs/design/`. |
| `docs/design/persistent-core-loop.md` | Runtime loop sketch mixing stable architecture with implementation plan | Merge | `docs/arch/overview.md` | Persistent runtime lifecycle now lives in the canonical overview; stale implementation-step content was removed from the active design set. |
| `docs/design/unified-dcs-data-plane.md` | Stable source-reconciliation and state-publication architecture | Move | `docs/arch/unified-dcs-data-plane.md` | Promoted because it defines durable system shape, publication surfaces, and reconciliation invariants rather than feature-local implementation detail. |
| `docs/design/agent-context-frames.md` | Agent-facing slice of the Core state boundary | Merge | `docs/arch/agent-service-boundary.md` | Agent state-consumption rules now live with the canonical Core-versus-Agent boundary doc. |
| `docs/knowledge/README.md` | Supporting knowledge hub | Rename + keep | `docs/knowledge/README.md` | Renamed from `COMMON.md` so the folder has a conventional entry doc while remaining a supporting-reference bucket rather than a canonical source of truth. |
| `docs/knowledge/audio-and-ptt.md` | Audio and PTT implementation learnings | Keep | in place | Keep as a supporting reference for mixer, binary audio, and PTT race-condition pitfalls; canonical ownership remains in `docs/arch/`, `docs/ipc/`, and `docs/design/`. |
| `docs/knowledge/jester-rio.md` | Jester execution and routing learnings | Keep | in place | Keep as a supporting reference for device-ID routing, wheel sequences, and matcher heuristics; durable intent-routing policy remains in `docs/adr/adr-007-intent-routing-radio-gating.md` and `docs/vaicom/`. |
| `docs/knowledge/launcher-and-toolchain.md` | Desktop shell, settings, and toolchain learnings | Keep | in place | Refreshed stale crate and frontend paths; keep as one supporting reference because launcher/runtime behavior, settings flow, and validation workflow still move together during local setup and troubleshooting. |
| `docs/knowledge/vaicom-and-dcs.md` | VAICOM, DCS-BIOS, and Lua integration learnings | Keep | in place | Refreshed stale pre-crate paths and legacy file names; keep as a supporting reference for field-proven integration pitfalls alongside the canonical VAICOM and data-plane docs. |
| `docs/knowledge/vr-system.md` | VR overlay implementation learnings | Keep | in place | Refreshed stale crate and frontend path references; keep as a supporting reference for SHM, atlas, preview, and OpenXR failure modes. |
| `.context/` | Focused deep dives | Keep | `.context/` | README now lists only narrow deep dives; shallow checklist and grading summaries were merged into `docs/specs/`, and the speech latency note was tightened and renamed. |
| `.context/checklist-state-machine.md` | Shallow checklist summary overlapping active specs | Merge + delete | `docs/specs/comms-intents/checklists.md` | Kept only stable checklist behavior boundaries and removed stale prose duplication. |
| `.context/voice-grading.md` | Shallow grading summary overlapping shared comms conventions | Merge + delete | `docs/specs/comms-intents/README.md` | Moved durable phrasing and grading guidance into the active comms spec set. |
| `.context/latency-pipeline-research.md` | Narrow latency deep dive with research-in-progress naming | Rename + trim | `.context/speech-latency-instrumentation.md` | Kept in `.context` because it is still a tricky cross-crate implementation topic, but removed stale framing and updated the crate paths. |
| `docs/archive/unified-dcs-data-plane-postmortem.md` | Historical execution postmortem | Move + archive | `docs/archive/unified-dcs-data-plane-postmortem.md` | Archived out of `.context/` because it records a specific implementation run rather than a narrow technical topic. |
| `docs/archive/jarvis-launcher-legacy-full.md` | Historical monolithic launcher reference | Move + archive | `docs/archive/jarvis-launcher-legacy-full.md` | Archived when the active launcher bucket was disbanded and launcher guidance moved into module-local docs plus canonical runbooks. |
| major module docs under `crates/*/src/` | Local ownership docs | Keep | in place | Module docs remain close to code. |
| `crates/kiki-runtime/README.md` | Runtime crate entry doc | Add and keep | `crates/kiki-runtime/README.md` | Added because `kiki-runtime` is a shared runtime boundary for desktop and headless modes. |
| `crates/kiki-runtime/architecture.md` | Runtime crate-local topology and stage-order doc | Add and keep | `crates/kiki-runtime/architecture.md` | Added because `kiki-runtime` owns multi-stage startup, reusable runtime services, and non-obvious desktop versus headless boundaries. |
| `crates/kiki-runtime/tests/README.md` | Runtime-local verification entry doc | Add and keep | `crates/kiki-runtime/tests/README.md` | Added because runtime tests are split across inline PTT event-loop coverage and feature-sensitive integration tests. |
| `crates/kiki-vr/architecture.md` | VR runtime wrapper architecture doc | Add and keep | `crates/kiki-vr/architecture.md` | Added because `kiki-vr` isolates `!Send` overlay state behind a dedicated thread and owns local DND and SHM publication behavior. |
| `crates/kiki-api/README.md` | HTTP and SSE crate entry doc | Add and keep | `crates/kiki-api/README.md` | Added because the reusable API boundary was large enough to justify a crate-level ownership and entry-points doc. |
| `crates/kiki-api/architecture.md` | Crate-local API flow doc candidate | Defer | not added | The crate README already captures ownership, public surface, runtime dependency, and the key HTTP/SSE constraints; a second local architecture doc would mostly duplicate `docs/arch/unified-dcs-data-plane.md` plus the crate's source layout. |
| `crates/kiki-api/tests/README.md` | Crate-local test guide candidate | Defer | not added | `cargo test -p kiki-api` already covers the unit-heavy `world_model`, `stream`, `subscriptions`, and `server` coverage plus `tests/stream_integration.rs`, and there are no extra fixtures or env vars that justify a separate test breadcrumb yet. |
| `crates/kiki-tools/README.md` | Operations-tools crate entry doc | Add and keep | `crates/kiki-tools/README.md` | Added because the crate groups several binaries and deeper submodule docs without a crate-level breadcrumb. |
| `crates/kiki-tools/architecture.md` | Crate-level toolbox architecture candidate | Defer | not added | The crate is intentionally a collection of divergent CLIs rather than one coherent runtime topology; the crate README plus `src/backup/architecture.md` already cover the only deeper local design that currently crosses the threshold. |
| `crates/kiki-tools/tests/README.md` | Crate-local test guide candidate | Defer | not added | `cargo test -p kiki-tools` already exercises the scattered unit coverage plus `tests/backup_integration.rs` and `tests/vaicom_live_test.rs` without extra harness setup, so a crate-level test README would mainly restate file names. |
| `crates/kiki-headless/` | Thin headless binary wrapper | Keep as-is | in place | No new breadcrumb doc yet; the binary stays small and delegates almost entirely to `kiki-runtime::wiring`. |
| `crates/kiki-elevated-helper/` | Small elevated helper binary | Keep as-is | in place | No new breadcrumb doc yet; the binary remains single-purpose and below the major-module threshold. |

## Deferred Follow-Up

- Revisit whether a generated secondary index is worth adding later. `MAP.md` remains canonical, and the current recommendation is to defer until a concrete machine-readable consumer exists.

## Validation Used In This Pass

- root navigation rewrite
- canonical `docs/adr/`, `docs/tech-debt/`, and `docs/harness/` bucket creation
- live reference updates after ADR moves
- replacement of stale `DOCUMENTATION.md` links
- doc path validation after the reorganization
