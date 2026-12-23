# MAP

## Start Here

- What is this project at a glance? → [README.md](README.md)
- What is the contribution workflow? → [WORKFLOW.md](WORKFLOW.md)
- How do I run the system locally? → [docs/getting-started.md](docs/getting-started.md)
- How do I verify the workspace? → [docs/getting-started.md#verification](docs/getting-started.md#verification)
- How do I debug Kiki and Rio on macOS or iPhone? → [Apple development verification](docs/guidelines/apple-development-verification.md)
- How do I transfer retained flight notes to Integration? → [Flight note transfer](docs/tools/integration-flight-notes.md)
- Where is the docs hub? → [docs/README.md](docs/README.md)
- Where are product and domain specs indexed? → [docs/specs/README.md](docs/specs/README.md)
- Where are desktop Audio/PTT settings workflows specified? → [docs/specs/desktop-ui-workflows.md](docs/specs/desktop-ui-workflows.md)
- Where is the self-contained Fallon radio lesson? → [docs/specs/radio-training-fallon-departure.md](docs/specs/radio-training-fallon-departure.md)
- How do I package and authorize the Fallon lesson? → [Local Fallon materials](kiki-rio/README.md#local-fallon-materials)
- Why does Rio own Training progress for standalone and paired clients? → [Training state ownership](docs/adr/standalone-training-state-ownership.md) and [cutover and regression cases](docs/specs/radio-training-transition.md)
- Where is the guidelines bucket index? → [docs/guidelines/README.md](docs/guidelines/README.md)
- What is the documentation standard for this repo? → [docs/guidelines/documentation-standard.md](docs/guidelines/documentation-standard.md)
- Where are the documentation review and gardening checklists? → [docs/guidelines/documentation-checklists.md](docs/guidelines/documentation-checklists.md)
- Where is the planning vocabulary and artifact ownership model? → [docs/guidelines/project-management-model.md](docs/guidelines/project-management-model.md)
- What are the PR title and description rules? → [docs/guidelines/pr-guideline.md](docs/guidelines/pr-guideline.md)
- What are the code review expectations? → [docs/guidelines/code-review-guideline.md](docs/guidelines/code-review-guideline.md)
- Where is the Rust error-handling policy (seams, thiserror, anyhow carve-outs, UI boundary)? → [docs/guidelines/error-handling.md](docs/guidelines/error-handling.md)
- Where are Rust-specific review checks? → [docs/guidelines/review-rust.md](docs/guidelines/review-rust.md)
- Where are TypeScript-specific review checks? → [docs/guidelines/review-typescript.md](docs/guidelines/review-typescript.md)
- Where are Kiki domain-specific review checks? → [docs/guidelines/review-domain.md](docs/guidelines/review-domain.md)

## Architecture, Boundaries, Decisions

- Where is the architecture bucket index? → [docs/arch/README.md](docs/arch/README.md)
- What is the overall system architecture? → [docs/arch/overview.md](docs/arch/overview.md)
- Where is the unified DCS data plane architecture? → [docs/arch/unified-dcs-data-plane.md](docs/arch/unified-dcs-data-plane.md)
- Where do Rio sessions start? → [Rio execution and module boundaries](docs/arch/rio-boundary.md#rio-execution-and-module-boundaries)
- Where is the Core vs Rio boundary? → [docs/arch/rio-boundary.md](docs/arch/rio-boundary.md)
- How do Activities authorize domain capabilities? → [docs/adr/activity-capability-and-client-boundaries.md](docs/adr/activity-capability-and-client-boundaries.md)
- Where are decision records indexed? → [docs/adr/README.md](docs/adr/README.md)
- Why does headless mode live in `kiki-runtime` + `kiki-headless`? → [docs/adr/headless-core-composition.md](docs/adr/headless-core-composition.md)
- What are the normative PTT channel assignment rules? → [docs/adr/channel-assignment-rules.md](docs/adr/channel-assignment-rules.md)
- Where are intent routing and radio gating rules documented? → [docs/adr/intent-routing-radio-gating.md](docs/adr/intent-routing-radio-gating.md)
- Where is the DCS source-selection policy documented? → [docs/adr/dcs-source-selection.md](docs/adr/dcs-source-selection.md)
- Where is the aircraft data architecture decision documented? → [docs/adr/aircraft-data-architecture.md](docs/adr/aircraft-data-architecture.md)
- Where is the IPC auth token decision documented? → [docs/adr/ipc-authentication.md](docs/adr/ipc-authentication.md)
- Where is the wire-format naming convention decision documented? → [docs/adr/wire-format-naming-convention.md](docs/adr/wire-format-naming-convention.md)
- Where is the contract source-of-truth policy documented? → [docs/adr/contract-source-of-truth.md](docs/adr/contract-source-of-truth.md)
- Where are provider ownership and explicit Core simulation decisions recorded? → [docs/adr/conversation-provider-and-core-simulation.md](docs/adr/conversation-provider-and-core-simulation.md)
- Where is external harness integration documented? → [docs/harness/README.md](docs/harness/README.md)
- Where is known structural debt tracked? → [docs/tech-debt/README.md](docs/tech-debt/README.md)

## Contracts and IPC

- Where is the contracts surface operational guide (codegen pipelines, identifier governance)? → [docs/arch/contracts.md](docs/arch/contracts.md)
- Where are the authoritative schemas? → [contracts/](contracts/)
- Which artifact is authoritative for each contract (tier registry)? → [contracts/README.md](contracts/README.md)
- Where is the WebSocket and PCM exchange for Rio? → [Voice v4](docs/ipc/rio-voice-v4.md)
- Where are intent definitions and grammar data? → [contracts/intents/](contracts/intents/)
- Where are per-aircraft data files? → [contracts/aircraft/](contracts/aircraft/)
- Where is the F-14 aircraft definition? → [contracts/aircraft/f-14/definition.json](contracts/aircraft/f-14/definition.json)
- Where is the F-14 Jester commands contract? → [contracts/aircraft/f-14/commands.json](contracts/aircraft/f-14/commands.json)
- Where are F-14 gauge readings defined? → [runtime reconstruction mappings](contracts/aircraft/f-14/gauge-reconstruction.json) and [unverified LUT estimates](contracts/aircraft/f-14/gauge-luts.json)
- How do I investigate DCS-BIOS readings for another control or aircraft? → [interpretation workflow](docs/knowledge/dcs-bios-interpretation-workflow.md)
- How do I reproduce the F-14B exporter required by the reading profile? → [exporter setup](docs/tools/f14-bios-profile-setup.md)
- Where is the aircraft definition schema? → [contracts/schemas/aircraft-definition.schema.json](contracts/schemas/aircraft-definition.schema.json)
- Where is the aircraft commands schema? → [contracts/schemas/aircraft-commands.schema.json](contracts/schemas/aircraft-commands.schema.json)
- Where are protocol narratives indexed? → [docs/ipc/README.md](docs/ipc/README.md)
- Where are the intended application roles and local administration boundary? → [application behavior](docs/specs/application-roles-and-lifecycle.md) and [administration/state handoff](docs/ipc/integration-admin.md)
- How do the Core and Rio communicate? → [docs/ipc/core-rio.md](docs/ipc/core-rio.md)
- How does desktop-to-Rio audio streaming work? → [docs/ipc/desktop-rio-audio.md](docs/ipc/desktop-rio-audio.md)
- How do I configure and verify a paired Rio host or Mac loopback? → [docs/ipc/remote-client.md](docs/ipc/remote-client.md)
- How does the native client discover local Rio and manage devices? → [docs/ipc/native-client.md](docs/ipc/native-client.md)
- How does VR shared memory IPC work? → [docs/ipc/vr-overlay-shmem.md](docs/ipc/vr-overlay-shmem.md)
- Where is the unified world-model contract? → [contracts/unified-state.schema.json](contracts/unified-state.schema.json)
- Where are tool request and response schemas? → [contracts/tool-request.schema.json](contracts/tool-request.schema.json) and [contracts/tool-response.schema.json](contracts/tool-response.schema.json)
- Where do API and speech requests share command admission and result handling? → [CoreRuntime tool dispatch](crates/kiki-runtime/src/runtime/tool_dispatch.rs)
- Where are UI event schemas? → [contracts/ui-event-voice-session.schema.json](contracts/ui-event-voice-session.schema.json), [contracts/ui-event-action-outcome.schema.json](contracts/ui-event-action-outcome.schema.json), [contracts/ui-event-ux.schema.json](contracts/ui-event-ux.schema.json)
- Where are capability stream envelope schemas? → [contracts/capability-snapshot.schema.json](contracts/capability-snapshot.schema.json), [contracts/capability-delta.schema.json](contracts/capability-delta.schema.json), [contracts/capability-request.schema.json](contracts/capability-request.schema.json)
- Where are the Core integration policies implemented? → [Rio architecture](docs/arch/rio-boundary.md), the [verified Integration module](crates/kiki-runtime/src/application/integration/verified_core_relay.rs).
- How do I publish a new tool to Rio? → [Device tool publication](docs/ipc/rio-voice-v4.md#device-capabilities), [DCS Core publication](docs/ipc/rio-voice-v4.md#dcs-core-relay), and the [shared conversation wire schema](contracts/rio-shared-conversation-v1.schema.json)
- Where is the callability entry sub-schema? → [contracts/schemas/callability-entry.schema.json](contracts/schemas/callability-entry.schema.json)
- Where is the telemetry payload sub-schema? → [contracts/schemas/telemetry-payload.schema.json](contracts/schemas/telemetry-payload.schema.json)
- Where is the state comms payload sub-schema? → [contracts/schemas/state-comms-payload.schema.json](contracts/schemas/state-comms-payload.schema.json)
- Where is the state delta payload sub-schema? → [contracts/schemas/state-delta-payload.schema.json](contracts/schemas/state-delta-payload.schema.json)

## Product, Domain, and Planning

- Where are the Fast Lane and Smart Lane interaction rules documented? → [docs/specs/interaction-model.md](docs/specs/interaction-model.md)
- Where are radio realism modes documented? → [docs/specs/radio-realism.md](docs/specs/radio-realism.md)
- Where are comm intent specs? → [docs/specs/comms-intents.md](docs/specs/comms-intents.md)
- Where is the system actions behavior spec? → [docs/specs/system-actions.md](docs/specs/system-actions.md)
- Where is the VAICOM adapter documented? → [crates/kiki-dcs/src/vaicom/README.md](crates/kiki-dcs/src/vaicom/README.md)
- Where are tool runbooks indexed? → [docs/tools/README.md](docs/tools/README.md)
- Where is the DCS patcher runbook? → [docs/tools/dcs-patcher-cli.md](docs/tools/dcs-patcher-cli.md)
- How do I record DCS producer lifecycle and player-change observations? → [producer recording procedure](docs/tools/vaicom-live-test.md#producer-association-recording)
- Where is the DCS backup and restore runbook? → [docs/tools/dcs-backup-cli.md](docs/tools/dcs-backup-cli.md)
- Where are the embedded VAICOM Lua sources? → [scripts/vaicom-lua/](scripts/vaicom-lua/) (compile-time embedded into patcher binary; see [README](scripts/vaicom-lua/README.md) for provenance and sync)
- Where is the desktop UI reorganization roadmap doc? → [docs/roadmap/desktop-ui-and-api-surface-reorganization.md](docs/roadmap/desktop-ui-and-api-surface-reorganization.md)
- Where is the roadmap for major target outcomes? → [docs/roadmap/README.md](docs/roadmap/README.md)
- Where is the Kiki-owned DCS Lua API guide? → [docs/knowledge/dcs-lua-api.md](docs/knowledge/dcs-lua-api.md)
- Where is copied upstream or vendor reference material? → [docs/knowledge/references/README.md](docs/knowledge/references/README.md)

## Major Modules

- Where is the Rust core documented? → [crates/kiki-core/src/README.md](crates/kiki-core/src/README.md)
- Where are observed mission identity and queued-action fences defined? → [Core–Rio context protocol](docs/ipc/core-rio.md#observed-mission-context) and [Core reducer](crates/kiki-core/src/mission_context.rs).
- Where are fixed navigation source qualification and true geometry defined? → [navigation protocol](docs/ipc/core-rio.md#fixed-references-and-relative-geometry) and [Core navigation](crates/kiki-core/src/navigation.rs).
- Where is the aircraft definition module? → [crates/kiki-core/src/aircraft/](crates/kiki-core/src/aircraft/)
- Where are Kiki's shared interaction rules defined? → [native General definition](crates/kiki-desktop/src/client_base_definition.rs) and [Rio provider ownership](docs/arch/rio-boundary.md#conversation-and-media-providers).
- Where does Training state live? → [Rio lesson](kiki-rio/internal/training/lesson.go) and [Rio topology](docs/arch/rio-boundary.md).
- Where is the per-aircraft PTT binding store? → [crates/kiki-runtime/src/ptt/aircraft_store.rs](crates/kiki-runtime/src/ptt/aircraft_store.rs)
- Where are per-aircraft PTT bindings stored at runtime? → `{AppPaths.root}/aircraft/{id}/ptt-bindings.json`
- Where is the speech pipeline documented? → [crates/kiki-speech/README.md](crates/kiki-speech/README.md)
- Where is the iOS client build/run and physical qualification procedure? → [docs/ipc/remote-client.md](docs/ipc/remote-client.md#ios-build-install-and-run)
- Where is the desktop backend documented? → [Desktop backend](crates/kiki-desktop/src/README.md) and [Windows native checks](crates/kiki-desktop/src/README.md#native-test-diagnostics)
- Where is the iOS client and native-media module documented? → [crates/kiki-desktop/src/README.md](crates/kiki-desktop/src/README.md#ios-client-and-native-media)
- Where does the desktop Rio client handle attachment and media? → [Socket worker](crates/kiki-desktop/src/client_transport.rs), [capture and upload](crates/kiki-desktop/src/client_input.rs), and [playback receipts](crates/kiki-desktop/src/client_output.rs).
- Where is serialized settings ownership and revision admission implemented? → [configuration authority](crates/kiki-runtime/README.md#configuration-authority)
- Where is the runtime services crate documented? → [crates/kiki-runtime/README.md](crates/kiki-runtime/README.md)
- Where does Core start shared listeners and adapter tasks? → [Core startup](crates/kiki-runtime/src/runtime/startup.rs)
- Where is the common local Integration adapter and macOS process proof? → [local administration](docs/ipc/integration-admin.md#common-adapter-and-reproducible-macos-proof) and [kiki-api](crates/kiki-api/README.md).
- Where is the HTTP API layer documented? → [crates/kiki-api/README.md](crates/kiki-api/README.md)
- Where are Rio setup and provider lifecycle documented? → [Go Rio guide](kiki-rio/README.md) and [Rio boundary](docs/arch/rio-boundary.md)
- Where is the headless runtime wrapper documented? → [crates/kiki-headless/README.md](crates/kiki-headless/README.md)
- Where is the VR runtime wrapper documented? → [crates/kiki-vr/README.md](crates/kiki-vr/README.md)
- Where is the desktop frontend documented? → [desktop/README.md](desktop/README.md)
- Where is the DCS-BIOS adapter documented? → [crates/kiki-dcs/src/dcs_bios/README.md](crates/kiki-dcs/src/dcs_bios/README.md)
- Where is DCS-BIOS mock exporter and testing guidance? → [crates/kiki-dcs/src/dcs_bios/testing-infrastructure.md](crates/kiki-dcs/src/dcs_bios/testing-infrastructure.md)
- Where is the DCS Lua adapter documented? → [crates/kiki-dcs/src/dcs_lua/README.md](crates/kiki-dcs/src/dcs_lua/README.md)
- Where is F-14 Jester device routing documented? → [crates/kiki-dcs/src/vaicom/jester/architecture.md](crates/kiki-dcs/src/vaicom/jester/architecture.md)
- Where is the VR compositor documented? → [crates/kiki-vr-compositor/README.md](crates/kiki-vr-compositor/README.md)
- Where is the Runtime-backed CLI documented? → [crates/kiki-cli/README.md](crates/kiki-cli/README.md)
- Where are Rust ops tools documented? → [crates/kiki-tools/README.md](crates/kiki-tools/README.md)
- Where is Rio documented? → [kiki-rio/README.md](kiki-rio/README.md) and [Memory lookup, storage and recovery](docs/arch/rio-boundary.md#rio-memory-boundary)
- Where are General preferences stored? → [Rio configuration](docs/arch/rio-boundary.md#general-configuration) and [retired preference storage](docs/tools/kiki-cli-memory.md)
- Where is captured radio traffic specified? → [radio behavior](docs/specs/interaction-model.md#relevant-captured-traffic)
- Where is intended Kiki desktop client-mode voice behavior documented? → [docs/specs/native-client-voice-session.md](docs/specs/native-client-voice-session.md)
- Where is the local Fallon Training runtime? → [Training setup](kiki-rio/README.md#fallon-training), [macOS voice installation](kiki-rio/README.md#install-and-qualify-macos-training-synthesis), [Training exchange](kiki-rio/internal/voice/training_exchange.go), and [Rio provider setup](kiki-rio/internal/voice/openai_setup.go)
- Where is DCS-free general voice chat specified? → [docs/specs/general-voice-chat.md](docs/specs/general-voice-chat.md)

## Codegen

- Where is the contract codegen orchestrator? → [scripts/codegen/index.js](scripts/codegen/index.js) (run via `npm run generate:contracts` from the repository root; requires root `npm ci` first for `json-schema-to-typescript`; supports `--check` for CI drift detection)
- Where is fresh Rust binding validation and generation? → [scripts/codegen/tsrs.js](scripts/codegen/tsrs.js) (`npm run validate:tsrs` checks; `npm run generate:tsrs` publishes). [Desktop contract types](crates/kiki-desktop-contracts/src/lib.rs) and [export roots](crates/kiki-desktop-contracts/src/contract_exports.rs) live in `kiki-desktop-contracts`.
- Where is private staging, output discovery and publication shared? → [scripts/codegen/staging.js](scripts/codegen/staging.js), with [regression tests](scripts/codegen/staging.test.mjs).
- Where is the enum/const/Rust codegen module? → [scripts/codegen/generate-enums.js](scripts/codegen/generate-enums.js)
- Where is the JSTS schema-to-TypeScript type generation module? → [scripts/codegen/generate-types.js](scripts/codegen/generate-types.js)
- Where is the post-codegen ts-rs import injector? → [scripts/codegen/inject-tsrs-imports.js](scripts/codegen/inject-tsrs-imports.js) (runs in private staging via the ts-rs runner; manual entry via `npm run codegen:tsrs-imports`; standalone check via `npm run codegen:tsrs-imports -- --check`)
- Where are the focused ts-rs import injector tests? → [scripts/codegen/inject-tsrs-imports.test.mjs](scripts/codegen/inject-tsrs-imports.test.mjs) (run via `npm run test:codegen:tsrs-imports`)
- Where are the generated TypeScript state types for desktop? → [desktop/src/contracts/generated-types.ts](desktop/src/contracts/generated-types.ts) (auto-generated from `contracts/` schemas; do not edit by hand)

## CI and Infrastructure

- Where are CI pipeline notes indexed? → [docs/ci/README.md](docs/ci/README.md)
- Where is the CI pipeline architecture documented? → [docs/ci/pipeline-architecture.md](docs/ci/pipeline-architecture.md)
- Where are explicit Apple, Windows desktop and RC qualification entrypoints? → [Apple CI workload](docs/ci/pipeline-architecture.md#apple-qualification-workload)
- Where is manual Linux inventory collection documented? → [Portable Linux preparation](docs/ci/pipeline-architecture.md#portable-linux-preparation-tools)
- Where is the documentation validation CI workflow? → [.github/workflows/docs.yml](.github/workflows/docs.yml)

## Supporting References

- Where is the speech audio pipeline deep dive? → [crates/kiki-speech/audio-pipeline.md](crates/kiki-speech/audio-pipeline.md)
- Where is the radio-session grammar deep dive? → [crates/kiki-speech/radio-session-grammar.md](crates/kiki-speech/radio-session-grammar.md)
- Where is the natural and low-latency voice control roadmap doc? → [docs/roadmap/natural-and-low-latency-voice-control.md](docs/roadmap/natural-and-low-latency-voice-control.md)
- Where is the telemetry completeness and source quality roadmap doc? → [docs/roadmap/telemetry-completeness-and-source-quality.md](docs/roadmap/telemetry-completeness-and-source-quality.md)
- Where is the provider-backed realtime voice path roadmap doc? → [docs/roadmap/provider-backed-realtime-voice-path.md](docs/roadmap/provider-backed-realtime-voice-path.md)
- Where is the Jester execution architecture documented? → [crates/kiki-dcs/src/vaicom/jester/architecture.md](crates/kiki-dcs/src/vaicom/jester/architecture.md)
- Where is Kiki-authored external integration knowledge collected? → [docs/knowledge/README.md](docs/knowledge/README.md)
- Where are DCS data source implementation notes? → [docs/arch/dcs-data-source-implementation.md](docs/arch/dcs-data-source-implementation.md)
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
- How do spatial observations reach Integration? → [Spatial IPC](docs/ipc/spatial.md), [local runtime](crates/kiki-spatial/README.md), [vision worker](kiki-vision-service/README.md)
- Where is the VR widget zone layout note? → [crates/kiki-vr/vr-widget-zone-layout.md](crates/kiki-vr/vr-widget-zone-layout.md)
- Where are system actions implementation notes? → [docs/arch/system-actions-flow.md](docs/arch/system-actions-flow.md)
- Where are VAICOM debugging case studies? → [docs/knowledge/vaicom-debugging-case-studies.md](docs/knowledge/vaicom-debugging-case-studies.md)

## Accepted deviations

None. Every AFDS §4 "should" path is present (AFDS §4).
