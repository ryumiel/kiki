# MAP

## Start Here

- What is this project at a glance? → [README.md](README.md)
- Where are product and domain specs indexed? → [docs/specs/README.md](docs/specs/README.md)
- Where is the deeper product interaction model? → [docs/specs/interaction-model.md](docs/specs/interaction-model.md)
- How do I run the system locally? → [docs/getting-started.md](docs/getting-started.md)
- How do I verify the workspace? → [docs/getting-started.md#verification](docs/getting-started.md#verification)
- Where is the docs hub? → [docs/README.md](docs/README.md)
- What is the documentation standard for this repo? → [docs/guidelines/documentation-standard.md](docs/guidelines/documentation-standard.md)
- Where is the planning vocabulary and artifact ownership model? → [docs/guidelines/project-management-model.md](docs/guidelines/project-management-model.md)
- Where are the documentation review and gardening checklists? → [docs/guidelines/documentation-checklists.md](docs/guidelines/documentation-checklists.md)
- Where is the ADR template? → [docs/guidelines/adr-template.md](docs/guidelines/adr-template.md)
- Where is the module-doc template? → [docs/guidelines/module-doc-template.md](docs/guidelines/module-doc-template.md)
- Where is the roadmap item template? → [docs/guidelines/roadmap-item-template.md](docs/guidelines/roadmap-item-template.md)
- Where is the tech debt template? → [docs/guidelines/tech-debt-template.md](docs/guidelines/tech-debt-template.md)
- What are the code review expectations? → [docs/guidelines/code-review-guideline.md](docs/guidelines/code-review-guideline.md)
- Where are Rust-specific review checks? → [docs/guidelines/review-rust.md](docs/guidelines/review-rust.md)
- Where are TypeScript-specific review checks? → [docs/guidelines/review-typescript.md](docs/guidelines/review-typescript.md)
- Where are Kiki domain-specific review checks? → [docs/guidelines/review-domain.md](docs/guidelines/review-domain.md)
- How are we migrating legacy docs? → [docs/guidelines/initial-gardening-guide.md](docs/guidelines/initial-gardening-guide.md)

## Architecture, Boundaries, Decisions

- What is the overall system architecture? → [docs/arch/overview.md](docs/arch/overview.md)
- Where is the unified DCS data plane architecture? → [docs/arch/unified-dcs-data-plane.md](docs/arch/unified-dcs-data-plane.md)
- Where is the Core vs Agent boundary? → [docs/arch/agent-service-boundary.md](docs/arch/agent-service-boundary.md)
- Where are accepted architecture decisions? → [docs/adr/README.md](docs/adr/README.md)
- Why does headless mode live in `kiki-runtime` + `kiki-headless`? → [docs/adr/adr-005-headless-core-mode.md](docs/adr/adr-005-headless-core-mode.md)
- What are the normative PTT channel assignment rules? → [docs/adr/adr-006-channel-assignment-rules.md](docs/adr/adr-006-channel-assignment-rules.md)
- Where are intent routing and radio gating rules documented? → [docs/adr/adr-007-intent-routing-radio-gating.md](docs/adr/adr-007-intent-routing-radio-gating.md)
- Where is the DCS source-selection policy documented? → [docs/adr/adr-008-dcs-source-selection.md](docs/adr/adr-008-dcs-source-selection.md)
- Where is the aircraft data architecture decision documented? → [docs/adr/adr-009-aircraft-data-architecture.md](docs/adr/adr-009-aircraft-data-architecture.md)
- Where is external harness integration documented? → [docs/harness/external-harness-boundary.md](docs/harness/external-harness-boundary.md)
- Where is known structural debt tracked? → [docs/tech-debt/README.md](docs/tech-debt/README.md)

## Contracts and IPC

- Where are the authoritative schemas? → [contracts/](contracts/)
- Where are intent definitions and grammar data? → [contracts/intents/](contracts/intents/)
- Where are per-aircraft data files? → [contracts/aircraft/](contracts/aircraft/)
- Where is the F-14 aircraft definition? → [contracts/aircraft/f-14/definition.json](contracts/aircraft/f-14/definition.json)
- Where is the F-14 DCS-BIOS catalog? → [contracts/aircraft/f-14/dcs-bios-catalog.json](contracts/aircraft/f-14/dcs-bios-catalog.json)
- Where is the F-14 Jester commands contract? → [contracts/aircraft/f-14/commands.json](contracts/aircraft/f-14/commands.json)
- Where is the aircraft definition schema? → [contracts/schemas/aircraft-definition.schema.json](contracts/schemas/aircraft-definition.schema.json)
- Where is the aircraft commands schema? → [contracts/schemas/aircraft-commands.schema.json](contracts/schemas/aircraft-commands.schema.json)
- How do the Core and Agent communicate? → [docs/ipc/core-agent.md](docs/ipc/core-agent.md)
- How does desktop-to-agent audio streaming work? → [docs/ipc/desktop-agent-audio.md](docs/ipc/desktop-agent-audio.md)
- Where is the VAICOM <-> DCS UDP transport documented? → [docs/ipc/vaicom-dcs-udp.md](docs/ipc/vaicom-dcs-udp.md)
- How does VR shared memory IPC work? → [docs/ipc/vr-overlay-shmem.md](docs/ipc/vr-overlay-shmem.md)
- Where is the unified world-model contract? → [contracts/unified-state.schema.json](contracts/unified-state.schema.json)
- Where are tool request and response schemas? → [contracts/tool-request.schema.json](contracts/tool-request.schema.json)
- Where are UI event schemas? → [contracts/ui-event-ux.schema.json](contracts/ui-event-ux.schema.json)

## Product, Domain, and Planning

- Where is the specs bucket entry point? → [docs/specs/README.md](docs/specs/README.md)
- Where are the Fast Lane and Smart Lane interaction rules documented? → [docs/specs/interaction-model.md](docs/specs/interaction-model.md)
- Where are radio realism modes documented? → [docs/specs/radio-realism.md](docs/specs/radio-realism.md)
- Where are persona boundaries documented? → [docs/specs/persona-boundaries.md](docs/specs/persona-boundaries.md)
- Where are comm intent specs? → [docs/specs/comms-intents.md](docs/specs/comms-intents.md)
- Where is the system actions behavior spec? → [docs/specs/system-actions.md](docs/specs/system-actions.md)
- Where is the VAICOM adapter documented? → [crates/kiki-dcs/src/vaicom/README.md](crates/kiki-dcs/src/vaicom/README.md)
- Where is the VAICOM patcher runbook? → [docs/tools/vaicom-patcher-cli.md](docs/tools/vaicom-patcher-cli.md)
- Where is the VAICOM live-test guide? → [docs/tools/vaicom-live-test.md](docs/tools/vaicom-live-test.md)
- Where is the roadmap for major target outcomes? → [docs/roadmap/README.md](docs/roadmap/README.md)
- Where is the project management model? → [docs/guidelines/project-management-model.md](docs/guidelines/project-management-model.md)
- Where is the Kiki-owned DCS Lua API guide? → [docs/knowledge/dcs-lua-api.md](docs/knowledge/dcs-lua-api.md)
- Where are external or vendor reference docs? → [docs/references/README.md](docs/references/README.md)
- Where are CLI tool docs? → [docs/tools/dcs-backup-cli.md](docs/tools/dcs-backup-cli.md)

## Major Modules

- Where is the Rust core documented? → [crates/kiki-core/src/README.md](crates/kiki-core/src/README.md)
- Where is the aircraft definition module? → [crates/kiki-core/src/aircraft/](crates/kiki-core/src/aircraft/)
- Where is the per-aircraft PTT binding store? → [crates/kiki-runtime/src/ptt/aircraft_store.rs](crates/kiki-runtime/src/ptt/aircraft_store.rs)
- Where are per-aircraft PTT bindings stored at runtime? → `{AppPaths.root}/aircraft/{id}/ptt-bindings.json`
- Where is the speech pipeline documented? → [crates/kiki-speech/README.md](crates/kiki-speech/README.md)
- Where is the desktop backend documented? → [crates/kiki-desktop/src/README.md](crates/kiki-desktop/src/README.md)
- Where is the runtime services crate documented? → [crates/kiki-runtime/README.md](crates/kiki-runtime/README.md)
- Where is the HTTP API layer documented? → [crates/kiki-api/README.md](crates/kiki-api/README.md)
- Where is the VR runtime wrapper documented? → [crates/kiki-vr/README.md](crates/kiki-vr/README.md)
- Where is the desktop frontend documented? → [desktop/README.md](desktop/README.md)
- Where is the DCS-BIOS adapter documented? → [crates/kiki-dcs/src/dcs_bios/README.md](crates/kiki-dcs/src/dcs_bios/README.md)
- Where is F-14 gauge denormalization guidance for DCS-BIOS telemetry? → [crates/kiki-dcs/src/dcs_bios/f14-gauge-reading.md](crates/kiki-dcs/src/dcs_bios/f14-gauge-reading.md)
- Where is DCS-BIOS mock exporter and testing guidance? → [crates/kiki-dcs/src/dcs_bios/testing-infrastructure.md](crates/kiki-dcs/src/dcs_bios/testing-infrastructure.md)
- Where is the DCS Lua adapter documented? → [crates/kiki-dcs/src/dcs_lua/README.md](crates/kiki-dcs/src/dcs_lua/README.md)
- Where is F-14 Jester device routing documented? → [crates/kiki-dcs/src/vaicom/jester/architecture.md](crates/kiki-dcs/src/vaicom/jester/architecture.md)
- Where is the VR compositor documented? → [crates/kiki-vr-compositor/README.md](crates/kiki-vr-compositor/README.md)
- Where are Rust ops tools documented? → [crates/kiki-tools/README.md](crates/kiki-tools/README.md)
- Where is the Agent Service documented? → [rio/README.md](rio/README.md)

## CI and Infrastructure

- Where is the CI LFS caching strategy documented? → [docs/ci/lfs-bandwidth-optimization.md](docs/ci/lfs-bandwidth-optimization.md)

## Supporting References

- Where is the docs hub? → [docs/README.md](docs/README.md)
- Where is the speech audio pipeline deep dive? → [crates/kiki-speech/audio-pipeline.md](crates/kiki-speech/audio-pipeline.md)
- Where is the radio-session grammar deep dive? → [crates/kiki-speech/radio-session-grammar.md](crates/kiki-speech/radio-session-grammar.md)
- Where is the natural and low-latency voice control roadmap doc? → [docs/roadmap/natural-and-low-latency-voice-control.md](docs/roadmap/natural-and-low-latency-voice-control.md)
- Where is the telemetry completeness and source quality roadmap doc? → [docs/roadmap/telemetry-completeness-and-source-quality.md](docs/roadmap/telemetry-completeness-and-source-quality.md)
- Where is the provider-backed realtime voice path roadmap doc? → [docs/roadmap/provider-backed-realtime-voice-path.md](docs/roadmap/provider-backed-realtime-voice-path.md)
- Where is the VR-native operator experience roadmap doc? → [docs/roadmap/vr-native-operator-experience.md](docs/roadmap/vr-native-operator-experience.md)
- Where is the Jester execution architecture documented? → [crates/kiki-dcs/src/vaicom/jester/architecture.md](crates/kiki-dcs/src/vaicom/jester/architecture.md)
- Where is Kiki-authored external integration knowledge collected? → [docs/knowledge/README.md](docs/knowledge/README.md)
- Where is the owned DCS Lua API reference? → [docs/knowledge/dcs-lua-api.md](docs/knowledge/dcs-lua-api.md)
- Where is the DCS source-selection decision documented? → [docs/adr/adr-008-dcs-source-selection.md](docs/adr/adr-008-dcs-source-selection.md)
- Where are DCS data source implementation notes? → [docs/arch/dcs-data-source-implementation.md](docs/arch/dcs-data-source-implementation.md)
- Where is the intent routing and radio gating decision documented? → [docs/adr/adr-007-intent-routing-radio-gating.md](docs/adr/adr-007-intent-routing-radio-gating.md)
- Where is the audio and PTT architecture note? → [docs/arch/audio-and-ptt.md](docs/arch/audio-and-ptt.md)
- Where are desktop UI signal and pilot-feedback surfaces documented? → [docs/arch/ui-observability.md](docs/arch/ui-observability.md)
- Where is the speech module architecture documented? → [crates/kiki-speech/architecture.md](crates/kiki-speech/architecture.md)
- Where is the audio backpressure model? → [crates/kiki-speech/audio-pipeline.md](crates/kiki-speech/audio-pipeline.md)
- Where are VAD thresholds and speech timeout semantics documented? → [crates/kiki-speech/audio-pipeline.md](crates/kiki-speech/audio-pipeline.md)
- Where are numbered callsign and radio-session grammar rules documented? → [crates/kiki-speech/radio-session-grammar.md](crates/kiki-speech/radio-session-grammar.md)
- Where is routing-category mapping documented? → [crates/kiki-core/src/intents/README.md](crates/kiki-core/src/intents/README.md)
- Where is the audio mixer implementation note? → [crates/kiki-runtime/audio-mixer.md](crates/kiki-runtime/audio-mixer.md)
- Where is the desktop app, settings, and toolchain note? → [crates/kiki-desktop/src/desktop-settings-and-toolchain.md](crates/kiki-desktop/src/desktop-settings-and-toolchain.md)
- Where is the Vosk recognizer design note? → [crates/kiki-speech/vosk-intent-recognizer.md](crates/kiki-speech/vosk-intent-recognizer.md)
- Where is the VR system architecture note? → [docs/arch/vr-system.md](docs/arch/vr-system.md)
- Where is the VR widget zone layout note? → [crates/kiki-vr/vr-widget-zone-layout.md](crates/kiki-vr/vr-widget-zone-layout.md)
- Where are system actions implementation notes? → [docs/arch/system-actions-flow.md](docs/arch/system-actions-flow.md)
- Where are VAICOM debugging case studies? → [docs/knowledge/vaicom-debugging-case-studies.md](docs/knowledge/vaicom-debugging-case-studies.md)
- Where are external reference materials collected? → [docs/references/README.md](docs/references/README.md)


