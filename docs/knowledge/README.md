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
Route narrow tricky internal topics to [../../.context/README.md](../../.context/README.md),
distill durable architecture or decision evidence into owned docs, and archive
or delete stale investigations once their important result has been merged
upward. Upstream or vendor reference material lives in
[docs/references/README.md](../references/README.md) so we do not mix
Kiki-authored integration guidance with external reference snapshots.

Some current files in this directory are legacy residents from earlier cleanup
passes and still need later reclassification. Do not add more internal
implementation or generic supporting-analysis docs here.

## Current Docs

| Doc | What it covers |
|-----|---------------|
| [VR System](vr-system.md) | VR compositor, SHM protocol, OpenXR layer, VrBridge pipeline, widget layout |
| [Audio & PTT](audio-and-ptt.md) | CPAL capture, PTT bridge, audio streaming protocol, xAI Realtime API |
| [VAICOM & DCS Integration](vaicom-and-dcs.md) | VAICOM PRO protocol, state assembly, radio gating, DCS-BIOS telemetry |
| [VAICOM Debugging Case Studies](vaicom-debugging-case-studies.md) | Protocol debugging investigations, relay-chain failures, and diagnostic patterns |
| [Jester RIO](jester-rio.md) | Jester command sequences, intent matching, state awareness, AIRIO integration |
| [Launcher, Settings & Toolchain](launcher-and-toolchain.md) | Desktop launcher/runtime behavior, settings flow, app data dirs, toolchain constraints, CI caching, doc validation |
| [DCS Data Source Investigation](dcs-data-source-investigation-appendix.md) | Field-level source-selection evidence and supporting analysis behind ADR-008 |
| [DCS Data Source Implementation](dcs-data-source-implementation.md) | Implementation-facing source-merge behavior, section ownership, and rollout notes |
| [Intent Routing & Radio Gating Appendix](intent-routing-and-radio-gating-appendix.md) | Detailed validation model and blocked-reason contract behind ADR-007 |
| [Intent Recognition & Audio Pipeline Review](intent-audio-pipeline.md) | Speech and audio pipeline review covering boundaries, testability, and risks |
| [Audio Pipeline Backpressure Model](audio-backpressure.md) | Failure propagation and buffering analysis for the dual-rate speech pipeline |
| [Audio Mixer](audio-mixer.md) | Mixer lane design, configuration, and desktop audio implementation notes |
| [Vosk Intent Recognizer](vosk-intent-recognizer.md) | Speech recognizer boundary, grammar mechanics, and fallback behavior |
| [VR Widget Zone Layout](vr-widget-zone-layout.md) | Zone-grid placement, theme behavior, and preview or settings design |
| [System Actions Implementation](system-actions-implementation.md) | Runtime flow, config, and agent or core integration for allowlisted `SYS.*` actions |

## Canonical references

- Repository index / "Where is X?": [MAP.md](../../MAP.md)
- Setup, run, verification, troubleshooting: [docs/getting-started.md](../getting-started.md)
- System architecture and current-vs-legacy transport: [docs/arch/overview.md](../arch/overview.md)
- IPC docs and contract entry points: [docs/ipc/README.md](../ipc/README.md)
- Authoritative schemas and data contracts: [contracts/](../../contracts/)
- Narrow tricky internal topics: [../../.context/README.md](../../.context/README.md)

## Related Docs

- [Architecture Overview](../arch/overview.md)
- [Getting Started](../getting-started.md)
- [VAICOM Adapter](../../crates/kiki-dcs/src/vaicom/README.md)
- [External References](../references/README.md)
- [Core-Agent IPC](../ipc/core-agent.md)
- [VR Overlay SHM](../ipc/vr-overlay-shmem.md)
- [Roadmap](../roadmap/README.md)
- [Documentation Standard](../guidelines/documentation-standard.md)
