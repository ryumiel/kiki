# Initial Gardening Inventory

**Status:** The initial AFDS gardening pass and the follow-up cleanups listed here, including the focused second-pass supporting-bucket classification work, the crate-local breadcrumb review, the design-bucket promotion of stable implemented docs, and the same-day follow-up that moved the VAICOM adapter entry doc into module-local ownership, were completed on 2026-03-07.

## Purpose

This inventory records:

- the target documentation structure after the initial AFDS migration pass
- the first-pass classification decisions for active and legacy docs
- the focused second-pass classification decisions for supporting and mixed-responsibility doc buckets
- follow-up cleanup already completed on the same date
- the final follow-up limited to the two deferred crate-local breadcrumb candidates
- the focused design-bucket promotion that moved stable implemented docs out of `docs/design/`
- cleanup intentionally deferred for later gardening

## At a Glance

### Completed on 2026-03-07

- root navigation cleanup and canonical bucket setup
- filename normalization across active design docs
- runtime breadcrumb updates and the first major-module breadcrumb pass under `crates/`
- durable-decision promotions into `docs/adr/`
- initial `.context` cleanup, rename, and borderline-topic review
- supporting-doc follow-up for `docs/knowledge/README.md`
- focused second-pass classification of supporting and mixed-responsibility doc buckets
- final follow-up limited to the deferred `kiki-api` and `kiki-tools` crate-local breadcrumb candidates
- focused design-bucket promotion of stable implemented docs into `docs/arch/` and `docs/archive/`
- stale-path refreshes across the remaining knowledge docs
- launcher-guidance cleanup, including archive moves and deletion of the stale launcher shim

### Still intentionally deferred

- a generated secondary index, unless a concrete machine-readable consumer appears

### Closed by the final crate-local review

- crate-level `architecture.md` and `tests/README.md` docs for `crates/kiki-api` and `crates/kiki-tools`; the final review kept them intentionally absent because neither crate currently has non-obvious local topology, extra harness setup, or a split verification path that would justify a second breadcrumb layer

## Target Structure

### Root entry points

- root: `AGENTS.md`, `MAP.md`, `README.md`

### Canonical documentation buckets

- `docs/arch/` for system architecture and boundaries
- `docs/adr/` for accepted decisions
- `docs/ipc/` for protocol narratives and examples
- `docs/specs/` for domain and feature behavior
- `docs/guidelines/` for stable repo guidance
- `docs/roadmap/` for milestone-level direction
- `docs/tech-debt/` for structural debt
- `docs/harness/` for external orchestration assumptions
- `docs/archive/` for historical docs
- `contracts/` for authoritative interfaces

### Supporting and active working buckets

- `docs/design/` for temporary unresolved design docs and implementation notes pending promotion or archive
- `docs/knowledge/` for Kiki-authored supporting knowledge and field notes
- `docs/references/` for upstream or vendor reference material that is useful locally but is not Kiki-owned truth

### Local and optional deep-dive docs

- `.context/` for narrowly scoped deep dives
- module-local `README.md`, `architecture.md`, and tests breadcrumbs under major crates when complexity justifies them

## Classified Documents

The tables below preserve the same inventory decisions as the original pass, but are grouped by area for easier scanning.

### Root Navigation and Shared Discovery Docs

| Path / bucket | Current role | Action | Destination | Notes |
|---------------|--------------|--------|-------------|-------|
| `AGENTS.md` | Canonical agent entry point | Rewrite and keep | `AGENTS.md` | Reduced to a navigator. |
| `MAP.md` | Canonical discovery index | Rewrite and keep | `MAP.md` | Reduced to a high-value question map. |
| `docs/README.md` | Docs-area hub | Rewrite and keep | `docs/README.md` | Now points to canonical buckets instead of acting as a second root index. |
| `docs/jarvis-launcher.md` | Legacy launcher navigation shim | Delete | deleted | Removed because the product name is stale and the file only duplicated navigation now owned by `desktop/README.md` plus canonical docs. |
| `docs/launcher/` | Secondary launcher docs bucket | Merge + delete | `desktop/README.md` + `crates/kiki-desktop/src/README.md` + `crates/kiki-runtime/README.md` + `docs/getting-started.md` + `docs/ipc/launcher-agent-audio.md` | Disbanded because the bucket duplicated module-local ownership and cross-linked existing canonical runbook and troubleshooting docs instead of owning unique durable truth. |

### Architecture, ADR, and Design-Bucket Decisions

| Path / bucket | Current role | Action | Destination | Notes |
|---------------|--------------|--------|-------------|-------|
| `docs/arch/overview.md` | System architecture | Keep | `docs/arch/overview.md` | Remains the canonical system-shape document. |
| `docs/arch/agent-service-boundary.md` | Architecture boundary | Keep | `docs/arch/agent-service-boundary.md` | Remains the canonical Core vs Agent split. |
| `docs/arch/adr-005-headless-core-mode.md` | ADR stored in the wrong bucket | Move | `docs/adr/adr-005-headless-core-mode.md` | Accepted decision. |
| `docs/design/adr-channel-assignment-rules.md` | ADR stored in the design bucket | Move + rename | `docs/adr/adr-006-channel-assignment-rules.md` | Accepted decision with a stable ADR id. |
| `docs/roadmap/README.md` | Milestone roadmap mixed with an accepted limitation | Trim and keep | `docs/roadmap/README.md` + `docs/tech-debt/` | The SHM consumer gap moved into explicit tech debt. |
| `docs/design/` | Feature design notes | Keep and trim | `docs/design/` | `docs/design/` now holds only a temporary residue of unresolved active feature work: the LiveKit voice-agent plan, the speech-grammar policy and implementation notes, structured commands, and the Vosk health-check follow-up. The intended steady state is for that bucket to shrink further as items are promoted into canonical buckets or archived. |
| `docs/design/intent-routing-and-radio-gating.md` | Durable routing and gating decision | Move + promote | `docs/adr/adr-007-intent-routing-radio-gating.md` | The later implementation appendix was promoted from `docs/design/` to `docs/arch/intent-routing-and-radio-gating-appendix.md` when the active design bucket was trimmed. |
| `docs/design/dcs-data-source-investigation.md` | Durable source-selection decision | Move + promote | `docs/adr/adr-008-dcs-source-selection.md` | The later supporting appendix and implementation companion were promoted from `docs/design/` to `docs/arch/` when the active design bucket was trimmed. |
| `docs/design/persistent-core-loop.md` | Runtime loop sketch mixing stable architecture with implementation plan | Merge | `docs/arch/overview.md` | Persistent runtime lifecycle now lives in the canonical overview; stale implementation-step content was removed from the active design set. |
| `docs/design/unified-dcs-data-plane.md` | Stable source-reconciliation and state-publication architecture | Move | `docs/arch/unified-dcs-data-plane.md` | Promoted because it defines durable system shape, publication surfaces, and reconciliation invariants rather than feature-local implementation detail. |
| `docs/design/agent-context-frames.md` | Agent-facing slice of the Core state boundary | Merge | `docs/arch/agent-service-boundary.md` | Agent state-consumption rules now live with the canonical Core-versus-Agent boundary doc. |

### Knowledge Bucket Decisions

| Path / bucket | Current role | Action | Destination | Notes |
|---------------|--------------|--------|-------------|-------|
| `docs/knowledge/README.md` | Supporting knowledge hub | Rename + keep | `docs/knowledge/README.md` | Renamed from `COMMON.md` so the folder has a conventional entry doc while remaining a supporting-reference bucket rather than a canonical source of truth. |
| `docs/knowledge/audio-and-ptt.md` | Audio and PTT implementation learnings | Keep | in place | Keep as a supporting reference for mixer, binary audio, and PTT race-condition pitfalls; canonical ownership remains in `docs/arch/`, `docs/ipc/`, and `docs/design/`. |
| `docs/knowledge/jester-rio.md` | Jester execution and routing learnings | Keep | in place | Keep as a supporting reference for device-ID routing, wheel sequences, and matcher heuristics; durable intent-routing policy remains in `docs/adr/adr-007-intent-routing-radio-gating.md` and the VAICOM adapter entry doc under `crates/kiki-dcs/src/vaicom/README.md`. |
| `docs/knowledge/launcher-and-toolchain.md` | Desktop shell, settings, and toolchain learnings | Keep | in place | Refreshed stale crate and frontend paths; keep as one supporting reference because launcher/runtime behavior, settings flow, and validation workflow still move together during local setup and troubleshooting. |
| `docs/knowledge/vaicom-and-dcs.md` | VAICOM, DCS-BIOS, and Lua integration learnings | Keep | in place | Refreshed stale pre-crate paths and legacy file names; keep as a supporting reference for field-proven integration pitfalls alongside the canonical VAICOM and data-plane docs. |
| `docs/knowledge/vr-system.md` | VR overlay implementation learnings | Keep | in place | Refreshed stale crate and frontend path references; keep as a supporting reference for SHM, atlas, preview, and OpenXR failure modes. |
| `crates/kiki-dcs/src/vaicom/README.md` | Kiki-owned VAICOM adapter entry doc | Move | `crates/kiki-dcs/src/vaicom/README.md` | Moved out of `docs/` once the page became module-owned adapter documentation rather than a distinct docs bucket entry point. |

### Second-Pass Supporting Bucket and Design-Outlier Follow-Up

| Path / bucket | Current role | Action | Destination | Notes |
|---------------|--------------|--------|-------------|-------|
| `docs/references/` | Explicit external-reference bucket | Add and keep | `docs/references/` | Added as the optional supporting bucket for upstream or vendor material that is useful locally but is not Kiki-owned truth. |
| `docs/dcs-references/` | Topic bucket holding external reference material | Dissolve | `docs/references/Sim_ControlAPI.md` | Replaced by the explicit external-reference bucket; the redundant HTML snapshot was deleted. |
| `docs/references/Sim_ControlAPI.md` | DCS Simulation Control API reference | Move + keep | `docs/references/Sim_ControlAPI.md` | Kept as vendor or external reference material rather than Kiki-authored analysis. |
| `docs/dcs-bios/` | Orphan topic bucket mixing Kiki-authored DCS-BIOS analysis | Dissolve | module-local docs under `crates/kiki-dcs/src/dcs_bios/` | Re-homed by ownership into the DCS-BIOS adapter docs instead of preserving a topical bucket. |
| `docs/dcs-bios/testing-infrastructure.md` | Kiki-authored DCS-BIOS adapter testing note | Move | `crates/kiki-dcs/src/dcs_bios/testing-infrastructure.md` | Kept close to the adapter module because it documents module-specific mock exporter and harness behavior. |
| `docs/dcs-bios/f14-gauge-reading.md` | Kiki-authored F-14 telemetry denormalization note | Move | `crates/kiki-dcs/src/dcs_bios/f14-gauge-reading.md` | Kept with the DCS-BIOS module because it directly informs telemetry extraction and calibration work. |
| `docs/design/project-rename-and-restructure.md` | Historical migration plan | Move + archive | `docs/archive/project-rename-and-restructure.md` | Archived because it records a completed workspace rename and crate-split migration rather than active implementation design. |
| `docs/design/ux-improvement-report.md` | UX analysis feeding an active roadmap | Move | `docs/roadmap/ux-improvement-report.md` | Re-homed with roadmap source material because it now acts as milestone input rather than active implementation design. |
| `docs/design/ux-improvement-report-addendum.md` | Companion UX and architecture review feeding an active roadmap | Move | `docs/roadmap/ux-improvement-report-addendum.md` | Re-homed alongside the UX roadmap and source analysis it informs. |

### Third-Pass Design Bucket Promotion

This follow-up promoted stable implemented cross-cutting docs into `docs/arch/`, archived stale completed plans, and left `docs/design/` only as a small temporary holding area for unresolved design work.

The keep-versus-promote rule for this pass was narrow: promote only docs that now describe stable implemented runtime boundaries, cross-cutting subsystem architecture, enduring supporting appendices to accepted decisions, milestone direction, or completed history; keep docs in `docs/design/` only when they still shape unresolved active feature work that does not yet fit a canonical bucket. The intended steady state is for `docs/design/` to become minimal or empty rather than to persist as a standing plan bucket.

| Path / bucket | Current role | Action | Destination | Notes |
|---------------|--------------|--------|-------------|-------|
| `docs/design/README.md` | Active design-bucket entry doc | Add and keep | `docs/design/README.md` | Added once stable implemented companions moved out of `docs/design/` so the remaining active design set stays discoverable. |
| `docs/design/intent-audio-pipeline.md` | Cross-crate speech and audio architecture review | Move | `docs/arch/intent-audio-pipeline.md` | Promoted because it documents stable cross-cutting runtime wiring, actor boundaries, and verification seams rather than an active feature plan. |
| `docs/design/vosk-intent-recognizer.md` | Implemented speech-recognition architecture | Move | `docs/arch/vosk-intent-recognizer.md` | Promoted because it defines the stable local speech pipeline, backend seam, and two-stage grammar-swap architecture. |
| `docs/design/vaicom-comms-model.md` | Implemented comms world-model architecture | Move | `docs/arch/vaicom-comms-model.md` | Promoted because it describes stable VAICOM transport, identity, frequency normalization, and freshness semantics owned by the Core data plane. |
| `docs/design/dcs-bios-catalog-and-subscriptions.md` | Implemented catalog and subscription architecture | Move | `docs/arch/dcs-bios-catalog-and-subscriptions.md` | Promoted because it defines stable catalog, delta, replay, and bounded-subscription behavior rather than an in-flight feature design. |
| `docs/design/dcs-data-source-implementation.md` | Implemented data-plane companion | Move | `docs/arch/dcs-data-source-implementation.md` | Promoted because it documents the current multi-source merge strategy and published world-model structure used across the system. |
| `docs/design/dcs-data-source-investigation-appendix.md` | Supporting source-analysis appendix | Move | `docs/arch/dcs-data-source-investigation-appendix.md` | Promoted alongside the unified data-plane family because it is now a stable supporting appendix for ADR-008 and the data-plane architecture docs. |
| `docs/design/intent-routing-and-radio-gating-appendix.md` | Implementation appendix for ADR-007 | Move | `docs/arch/intent-routing-and-radio-gating-appendix.md` | Promoted because it now serves as the stable architecture companion to the accepted routing and radio-gating decision. |
| `docs/design/audio-mixer.md` | Implemented audio playback architecture | Move | `docs/arch/audio-mixer.md` | Promoted because the lane-based mixer is a stable cross-cutting runtime architecture used by the desktop shell and agent audio path. |
| `docs/design/vr-widget-zone-layout.md` | Implemented VR overlay layout architecture | Move | `docs/arch/vr-widget-zone-layout.md` | Promoted because it describes stable zone layout, theme, and SHM-published overlay behavior spanning desktop, VR runtime, and compositor components. |
| `docs/design/system-actions.md` | Implemented system-actions architecture | Move | `docs/arch/system-actions.md` | Promoted because it documents the stable confirmation, cooldown, and execution path for the shipped `SYS.*` feature set. |
| `docs/design/e2e-comm-flow.md` | Historical end-to-end implementation plan with stale checklist state | Move + archive | `docs/archive/e2e-comm-flow.md` | Archived because it records a completed implementation walkthrough rather than active design or canonical architecture. |
| `docs/design/ui-reorganization.md` | Completed desktop sidebar restructure plan | Move + archive | `docs/archive/ui-reorganization.md` | Archived because it documents a completed launcher UI reshape that is now referenced only as historical prior work. |

### `.context` and Archive Decisions

| Path / bucket | Current role | Action | Destination | Notes |
|---------------|--------------|--------|-------------|-------|
| `.context/` | Focused deep dives | Keep | `.context/` | README now lists only narrow deep dives; shallow checklist and grading summaries were merged into `docs/specs/`, and the speech latency note was tightened and renamed. |
| `.context/checklist-state-machine.md` | Shallow checklist summary overlapping active specs | Merge + delete | `docs/specs/comms-intents/checklists.md` | Kept only stable checklist behavior boundaries and removed stale prose duplication. |
| `.context/voice-grading.md` | Shallow grading summary overlapping shared comms conventions | Merge + delete | `docs/specs/comms-intents/README.md` | Moved durable phrasing and grading guidance into the active comms spec set. |
| `.context/latency-pipeline-research.md` | Narrow latency deep dive with research-in-progress naming | Rename + trim | `.context/speech-latency-instrumentation.md` | Kept in `.context` because it is still a tricky cross-crate implementation topic, but removed stale framing and updated the crate paths. |
| `docs/archive/unified-dcs-data-plane-postmortem.md` | Historical execution postmortem | Move + archive | `docs/archive/unified-dcs-data-plane-postmortem.md` | Archived out of `.context/` because it records a specific implementation run rather than a narrow technical topic. |
| `docs/archive/jarvis-launcher-legacy-full.md` | Historical monolithic launcher reference | Move + archive | `docs/archive/jarvis-launcher-legacy-full.md` | Archived when the active launcher bucket was disbanded and launcher guidance moved into module-local docs plus canonical runbooks. |

### Module-Local Breadcrumb Decisions

| Path / bucket | Current role | Action | Destination | Notes |
|---------------|--------------|--------|-------------|-------|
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
- The `kiki-api` and `kiki-tools` crate-local breadcrumb candidates were re-reviewed on 2026-03-07 and remain intentionally absent. Reopen them only if either crate gains non-obvious local topology, extra harness setup, or a split verification path that is no longer legible from the crate README plus nearby module docs.
- With the final crate-local review and the focused design-bucket promotion complete, the remaining `docs/design/` set is limited to active feature work. Reopen design-bucket cleanup only if more stable implemented docs accumulate there again or if a concrete consumer justifies a generated secondary index.

## Validation Used In This Pass

- root navigation rewrite
- canonical `docs/adr/`, `docs/tech-debt/`, and `docs/harness/` bucket creation
- live reference updates after ADR moves
- replacement of stale `DOCUMENTATION.md` links
- doc path validation after the reorganization
- focused supporting-bucket reclassification into `docs/references/`, `docs/roadmap/`, `docs/archive/`, and `crates/kiki-dcs/src/dcs_bios/`
- doc path validation after the second-pass moves
- doc port validation after the second-pass moves
- doc path and port validation after promoting stable implemented docs from `docs/design/` into `docs/arch/` and `docs/archive/`
- markdown lint via the same `markdownlint-cli2` invocation used by `scripts/hooks/pre-commit`
