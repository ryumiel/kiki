# Initial Gardening Inventory

**Status:** Initial pass completed for root navigation and canonical doc buckets on 2026-03-07. Follow-up filename normalization, runtime breadcrumb updates, durable-decision promotions, initial `.context` cleanup, the first design-to-architecture promotions, and the borderline `.context` review were also applied on 2026-03-07.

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
- module-local `README.md` and `architecture.md` files under major crates

## Classified Documents

| Path / bucket | Current role | Action | Destination | Notes |
|---------------|--------------|--------|-------------|-------|
| `AGENTS.md` | Canonical agent entry point | Rewrite and keep | `AGENTS.md` | Reduced to a navigator. |
| `MAP.md` | Canonical discovery index | Rewrite and keep | `MAP.md` | Reduced to a high-value question map. |
| `docs/README.md` | Docs-area hub | Rewrite and keep | `docs/README.md` | Now points to canonical buckets instead of acting as a second root index. |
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
| `docs/knowledge/` | Supporting knowledge base | Keep | `docs/knowledge/` | Audit found the current files are supporting references, not immediate promotion candidates. |
| `.context/` | Focused deep dives | Keep | `.context/` | README now lists only narrow deep dives; shallow checklist and grading summaries were merged into `docs/specs/`, and the speech latency note was tightened and renamed. |
| `.context/checklist-state-machine.md` | Shallow checklist summary overlapping active specs | Merge + delete | `docs/specs/comms-intents/checklists.md` | Kept only stable checklist behavior boundaries and removed stale prose duplication. |
| `.context/voice-grading.md` | Shallow grading summary overlapping shared comms conventions | Merge + delete | `docs/specs/comms-intents/README.md` | Moved durable phrasing and grading guidance into the active comms spec set. |
| `.context/latency-pipeline-research.md` | Narrow latency deep dive with research-in-progress naming | Rename + trim | `.context/speech-latency-instrumentation.md` | Kept in `.context` because it is still a tricky cross-crate implementation topic, but removed stale framing and updated the crate paths. |
| `docs/archive/unified-dcs-data-plane-postmortem.md` | Historical execution postmortem | Move + archive | `docs/archive/unified-dcs-data-plane-postmortem.md` | Archived out of `.context/` because it records a specific implementation run rather than a narrow technical topic. |
| major module docs under `crates/*/src/` | Local ownership docs | Keep | in place | Module docs remain close to code. |
| `crates/kiki-runtime/README.md` | Runtime crate entry doc | Add and keep | `crates/kiki-runtime/README.md` | Added because `kiki-runtime` is a shared runtime boundary for desktop and headless modes. |

## Deferred Follow-Up

- Revisit whether a generated secondary index is worth adding later. `MAP.md` remains canonical, and the current recommendation is to defer until a concrete machine-readable consumer exists.

## Validation Used In This Pass

- root navigation rewrite
- canonical `docs/adr/`, `docs/tech-debt/`, and `docs/harness/` bucket creation
- live reference updates after ADR moves
- replacement of stale `DOCUMENTATION.md` links
- doc path validation after the reorganization
