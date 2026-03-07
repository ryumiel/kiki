# Archive

This bucket is a retiring repo-local cleanup area from earlier gardening. It
is closed to new entries and should shrink toward removal rather than become a
permanent documentation home.

Do not add new files here. When touching an archived file, either extract any
still-useful durable content into owned docs and delete the old file, or delete
the file outright if it no longer justifies separate retention.

Historical documentation preserved for reference while the remaining items are
being reclassified or retired.

## MVP Development

| Document | Description |
|----------|-------------|
| [Project Overview](ProjectOverview.md) | Original requirements and vision |
| [Implementation Plan](ImplementationPlan.md) | MVP phase tracking (completed) |

## Archived Analyses

| Document | Description |
|----------|-------------|
| [Unified DCS Data Plane Postmortem](unified-dcs-data-plane-postmortem.md) | Historical execution postmortem moved out of `.context/` during scope cleanup. |
| [Documentation Alignment Audit (2026-03)](documentation-alignment-audit-2026-03.md) | Historical record of the March 2026 documentation-alignment sweep after the remediation work completed. |
| [DCS Data Source Investigation Appendix](dcs-data-source-investigation-appendix.md) | Historical field-level evidence behind ADR-008 after the durable policy and active architecture were promoted. |
| [Intent Routing and Radio Gating Appendix](intent-routing-and-radio-gating-appendix.md) | Historical validation-model appendix behind ADR-007 after the decision and active architecture were promoted. |
| [Intent Audio Pipeline](intent-audio-pipeline.md) | Dated architecture review preserved after active speech and audio guidance moved into owned docs. |
| [Jarvis Launcher Legacy Full Doc](jarvis-launcher-legacy-full.md) | Historical pre-crate launcher monolith preserved after active launcher guidance moved into module-local docs. |
| [Legacy Comms Intents Full Draft](legacy-comms-intents-full.md) | Historical long-form comms draft archived after the active spec set was split into focused family pages. |
| [VAICOM Integration Report](vaicom-integration-report.md) | Historical pre-reorg VAICOM implementation report preserved after transport docs, tool runbooks, and module-local notes were split into their owning buckets. |

## Archived Phase Documents

- [Phase 21: DCS Lua Integration](phase-21-dcs-lua-integration.md) - Original TCP-based approach
- [Phase 22: Comm Automation](phase-22-comm-automation.md) - Comm menu automation design
- [Phase 23: Jester Integration](phase-23-jester-integration.md) - Jester AIRIO integration
- [Phase 24: Mission Context](phase-24-mission-context.md) - Mission state awareness
- [Phase 25: Message Interception](phase-25-message-interception.md) - Radio message handling

**Note**: These documents describe the original TCP-based Lua integration approach (port 44100) that included command/control.
VAICOM PRO UDP integration (ports 33491/33492/44111) superseded TCP for comm/Jester command execution in January 2026.
The runtime may still use TCP `44100` as an optional telemetry/events feed (Core connects as a client); see `src/adapters/dcs_lua/`.

## Superseded Design Documents

| Document | Description |
|----------|-------------|
| [Project Rename & Workspace Restructure](project-rename-and-restructure.md) | Historical workspace rename and crate-split migration plan preserved after the transition completed. |
| [Speech Grammar Addressing Policy](speech-grammar-addressing-policy.md) | Historical proposal retained after recipient addressing rules became module-local speech architecture. |
| [Speech Grammar Addressing Policy Implementation Notes](speech-grammar-addressing-policy-implementation-notes.md) | Historical migration checklist retained after the `routing_category`, `GroundCrew`, and `Jester` work landed. |
| [Structured Commands](structured-commands.md) | Historical universal-mode design plan retained after structured parsing became part of the speech module architecture. |
| [Startup Vosk Health Check + Error UX Path](vosk-health-check.md) | Historical rollout plan retained after the speech health gate became implemented runtime behavior. |
| [Jester Deep Integration](jester-deep-integration.md) | Historical design and rollout record retained after the VAICOM module docs became the canonical Jester home. |
| [VR Overlay](VROverlay.md) | SteamVR/OpenVR overlay research — superseded by OpenXR API layer (`openxr-layer/`) |
| [VAICOM and DCS-BIOS Bug Fix Plan](vaicom-dcsbios-bugfix.md) | Compressed archive summary with link to full historical artifact |
