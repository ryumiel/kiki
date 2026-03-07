# Documentation Alignment Audit (2026-03)

This audit captures repository-owned documentation that drifted from current implementation or AFDS ownership rules during the March 2026 review pass.

**Status:** Closed on 2026-03-07 after the remediation sweep landed. This file
remains as the historical record of the audit and the fixes that followed.

## Scope

- Included: root docs, `docs/`, major module docs under `crates/`, `desktop/`, `rio/`, and `openxr-layer/`.
- Excluded: `third_party/`, `.omc/`, `.claude/`, generated harness artifacts, and archived vendor snapshots unless they were still referenced by active docs.

## Action Legend

- `Update` — keep the doc in place, but revise content to match code or current naming.
- `Promote / Merge` — move durable implementation truth into a canonical bucket or module-local doc, then trim the source.
- `Archive` — historical value remains, but the doc should not stay in an active bucket.
- `Remove` — safe to delete after extracting any remaining durable content.

## Batch Status

| Batch | Scope | Status | Notes |
|------|-------|--------|-------|
| 1 | Root navigation and onboarding | Resolved | Onboarding and structure prose now match current crate ownership and runtime entry points. |
| 2 | Canonical architecture and IPC | Resolved | Active architecture docs now reflect current crate paths, ownership, and system action names. |
| 3 | Specs and intent docs | Resolved | The JTAC family page was renamed and the legacy comms monolith moved to archive. |
| 4 | Transitional and supporting docs | Resolved | Implemented speech and Jester design notes moved to archive or owning module docs; `docs/design/` is back to a small transitional bucket. |
| 5 | Module-local breadcrumb docs | Resolved | Module docs and VR compositor notes now point at current paths, binaries, and consumers. |

## Batch 1: Root Navigation And Onboarding

| Path | Action | Reason |
|------|--------|--------|
| [../getting-started.md](../getting-started.md) | Update | Still presents `kiki-cli` as if it lives under `kiki-core` in the repo tree and examples, while the binary now lives in [../../crates/kiki-tools/README.md](../../crates/kiki-tools/README.md) and [../../crates/kiki-tools/Cargo.toml](../../crates/kiki-tools/Cargo.toml). |

Observed as aligned on this pass: [../../README.md](../../README.md), [../../AGENTS.md](../../AGENTS.md), [../../MAP.md](../../MAP.md), and [../README.md](../README.md).

## Batch 2: Canonical Architecture And IPC

| Path | Action | Reason |
|------|--------|--------|
| [../arch/overview.md](../arch/overview.md) | Update | Still placed `kiki-cli` under `kiki-core` and said it had no `kiki-runtime` dependency, but the binary now lives in [../../crates/kiki-tools/README.md](../../crates/kiki-tools/README.md) and depends on `kiki-runtime` via [../../crates/kiki-tools/Cargo.toml](../../crates/kiki-tools/Cargo.toml). Active universal-mode details now point at [../../crates/kiki-speech/architecture.md](../../crates/kiki-speech/architecture.md). |
| [../arch/audio-and-ptt.md](../arch/audio-and-ptt.md) | Update | Still references pre-split code paths such as `src/ui-desktop`, `agent-service/src`, and `launcher/src`, while current implementation lives under [../../crates/kiki-runtime/src](../../crates/kiki-runtime/src), [../../rio/src](../../rio/src), and [../../desktop/src](../../desktop/src). |
| [../arch/system-actions-flow.md](../arch/system-actions-flow.md) | Update | Documents `SYS.TOGGLE_OVERLAY`, but the runtime allowlist and execution path implement `SYS.TOGGLE_PERF_OVERLAY` in [../../crates/kiki-runtime/src/tool_bridge.rs](../../crates/kiki-runtime/src/tool_bridge.rs) and [../../crates/kiki-core/src/contracts/mod.rs](../../crates/kiki-core/src/contracts/mod.rs). |

Observed as aligned enough to keep in place on this pass: [../ipc/README.md](../ipc/README.md), [../ipc/core-agent.md](../ipc/core-agent.md), [../ipc/launcher-agent-audio.md](../ipc/launcher-agent-audio.md), [../arch/agent-service-boundary.md](../arch/agent-service-boundary.md), [../arch/unified-dcs-data-plane.md](../arch/unified-dcs-data-plane.md), [../arch/dcs-data-source-implementation.md](../arch/dcs-data-source-implementation.md), [../arch/vaicom-comms-model.md](../arch/vaicom-comms-model.md), [../arch/dcs-bios-catalog-and-subscriptions.md](../arch/dcs-bios-catalog-and-subscriptions.md), and [../arch/vr-system.md](../arch/vr-system.md).

## Batch 3: Specs And Intent Docs

| Path | Action | Reason |
|------|--------|--------|
| [../specs/system-actions.md](../specs/system-actions.md) | Update | Pilot-facing spec still documents `SYS.TOGGLE_OVERLAY`, but the actual contract allowlist is `SYS.TOGGLE_PERF_OVERLAY` in [../../crates/kiki-core/src/contracts/mod.rs](../../crates/kiki-core/src/contracts/mod.rs) and [../../contracts/intent-export-metadata.json](../../contracts/intent-export-metadata.json). |
| [../specs/comms-intents.md](../specs/comms-intents.md) | Update | The active navigation still labels the mixed family page as “Flight, Ground Crew, and Jester” even though the current page also covers JTAC via [../../intent_definitions/jtac.json](../../intent_definitions/jtac.json). |
| [../specs/comms-intents/README.md](../specs/comms-intents/README.md) | Update | Same JTAC omission as the parent index, plus its legacy backlink should point to archive after the old monolith moves out of the active specs bucket. |
| [../specs/comms-intents/flight-ground-jester-jtac.md](../specs/comms-intents/flight-ground-jester-jtac.md) | Update / Rename | The page title omitted JTAC even though the file already listed [../../intent_definitions/jtac.json](../../intent_definitions/jtac.json) as canonical intent data. |
| [legacy-comms-intents-full.md](legacy-comms-intents-full.md) | Archive | This was an explicitly historical draft and no longer belongs in the active `docs/specs/` bucket. Backlinks now point into [README.md](README.md). |

## Batch 4: Transitional And Supporting Docs

| Path | Action | Reason |
|------|--------|--------|
| [speech-grammar-addressing-policy.md](speech-grammar-addressing-policy.md) | Promote / Merge | The policy is no longer just proposed. Its core model is implemented in [../../crates/kiki-speech/src/addressing_policy.rs](../../crates/kiki-speech/src/addressing_policy.rs), [../../intent_definitions/_recipient_map.json](../../intent_definitions/_recipient_map.json), [../../intent_definitions/_grammar_tokens.json](../../intent_definitions/_grammar_tokens.json), and [../../crates/kiki-speech/architecture.md](../../crates/kiki-speech/architecture.md). |
| [speech-grammar-addressing-policy-implementation-notes.md](speech-grammar-addressing-policy-implementation-notes.md) | Remove or Archive | The migration it tracked (`routing_category`, `GroundCrew`, `Jester`, separated grammar token sets) is already present in code and intent data. |
| [jester-deep-integration.md](jester-deep-integration.md) | Promote / Archive split | Durable Jester execution ownership already lives in [../../crates/kiki-dcs/src/vaicom/README.md](../../crates/kiki-dcs/src/vaicom/README.md) and [../../crates/kiki-dcs/src/vaicom/jester/architecture.md](../../crates/kiki-dcs/src/vaicom/jester/architecture.md). The remaining rollout history and completed phases belong in archive. |
| [vosk-health-check.md](vosk-health-check.md) | Promote / Archive split | The implemented health-check behavior is now reflected in [../../crates/kiki-speech/README.md](../../crates/kiki-speech/README.md), [../../crates/kiki-runtime/src/wiring.rs](../../crates/kiki-runtime/src/wiring.rs), and [../../crates/kiki-desktop/src/wiring.rs](../../crates/kiki-desktop/src/wiring.rs). |
| [structured-commands.md](structured-commands.md) | Update status and consider promotion | Command parsing, recipient resolution, and universal-mode resolution already exist in [../../crates/kiki-speech/README.md](../../crates/kiki-speech/README.md), [../../crates/kiki-speech/architecture.md](../../crates/kiki-speech/architecture.md), and [../../crates/kiki-speech/src/universal_resolver.rs](../../crates/kiki-speech/src/universal_resolver.rs). |
| [../tools/vaicom-live-test.md](../tools/vaicom-live-test.md) | Update | Operational ownership still talks about “kiki-core” as the main binary surface even though the binaries and runtime-backed CLI are owned by [../../crates/kiki-tools/README.md](../../crates/kiki-tools/README.md). |
| [../tools/vaicom-patcher-cli.md](../tools/vaicom-patcher-cli.md) | Update | Workflow prose still describes the follow-on runtime surface as “kiki-core”; align it with [../../crates/kiki-tools/README.md](../../crates/kiki-tools/README.md) and the current CLI ownership. |

Observed as aligned enough to keep in place on this pass: [../design/livekit-voice-agent.md](../design/livekit-voice-agent.md), [../knowledge/README.md](../knowledge/README.md), [../references/README.md](../references/README.md), [../roadmap/README.md](../roadmap/README.md), and [../archive/README.md](../archive/README.md).

## Batch 5: Module-Local Breadcrumb Docs

| Path | Action | Reason |
|------|--------|--------|
| [../../crates/kiki-core/src/README.md](../../crates/kiki-core/src/README.md) | Update | Still claims a standalone `src/cli/` path and lists runtime-only dependencies (`cpal`, `gilrs`) that are not present in [../../crates/kiki-core/Cargo.toml](../../crates/kiki-core/Cargo.toml). |
| [../../crates/kiki-desktop/src/architecture.md](../../crates/kiki-desktop/src/architecture.md) | Update | Still cites `src/ui-desktop/wiring.rs` as the canonical stage source instead of current crate-local paths. |
| [../../crates/kiki-vr-compositor/README.md](../../crates/kiki-vr-compositor/README.md) | Update | Still says the OpenXR layer is “planned” and advertises `--config-preview`, but the current preview binary exposes `--config`, `--standalone`, and `--headless` in [../../crates/kiki-vr-compositor/src/bin/preview.rs](../../crates/kiki-vr-compositor/src/bin/preview.rs), and the consumer already exists in [../../openxr-layer/README.md](../../openxr-layer/README.md). |
| [../../crates/kiki-vr-compositor/architecture.md](../../crates/kiki-vr-compositor/architecture.md) | Update | Same OpenXR “planned” drift and outdated preview-mode description as the crate README. |
| [../../crates/kiki-dcs/src/vaicom/README.md](../../crates/kiki-dcs/src/vaicom/README.md) | Update after reclassification | It previously treated [jester-deep-integration.md](jester-deep-integration.md) as an active shaping doc. The link now points at the archived historical record instead. |

## Remediation Outcome

1. Updated onboarding and active architecture/spec docs to current crate ownership, runtime paths, and system-action identifiers.
2. Renamed the JTAC-inclusive comms family page and archived the legacy comms monolith.
3. Moved implemented speech and Jester design plans to archive after promoting active truth into owning module docs.
4. Refreshed module-local breadcrumbs and VR compositor docs so active cross-links now point at current binaries, flags, and consumers.
