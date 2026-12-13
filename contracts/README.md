# Contracts

Registry of which artifact is authoritative for each shape that crosses a boundary in this repository. [AFDS §5.6](../docs/guidelines/documentation-standard.md) defines the tiers and the rules; [contract-source-of-truth.md](../docs/adr/contract-source-of-truth.md) records why code-originated types and data-originated shapes have different sources of truth. Operational detail (codegen pipelines, identifier governance) is in [docs/arch/contracts.md](../docs/arch/contracts.md).

Every artifact under `contracts/` belongs to exactly one tier below. Two kinds of file here are not artifacts: the `README.md` files, which are this registry and the folder guides, and `intents/_example.json`, the authoring template that [intents/README.md](intents/README.md) owns; every loader skips it (`scripts/codegen/generate-enums.js`, `scripts/validate-intent-contracts.mjs`, and `IntentCatalog::load` in `crates/kiki-core/src/intents/catalog.rs`) and it defines nothing. A PR that adds an artifact registers it here; if two artifacts claim the same shape, the PR reconciles them.

The [v3 test vectors](fixtures/rio-voice-v3.json) are curated examples for both
clients. The contract check also validates the
[shared conversation test vectors](fixtures/rio-shared-conversation-v1.json).

## Tiers

### Code-originated cross-boundary types

Authoritative artifact: the Rust type. `#[derive(TS)]` exports are registered in `crates/kiki-desktop-contracts/src/contract_exports.rs`. Ordinary Rust tests exercise those roots and their dependencies in private temporary directories; they never publish bindings. `npm run validate:tsrs` freshly exports, injects imports and formats in staging, then compares with `desktop/src/contracts/`. `npm run generate:tsrs` explicitly publishes normalized exports there. Both commands discover emitted files and compare them with repository files carrying the ts-rs banner, so missing, new and obsolete outputs are checked as well as content changes. See [generation architecture](../docs/arch/contracts.md) for registration and platform coverage. Wire-format field naming follows [wire-format-naming-convention.md](../docs/adr/wire-format-naming-convention.md).

The General editor commands use `Target`, `Update` and `Reply` from
`crates/kiki-desktop-contracts/src/general_settings.rs`. Their generated
TypeScript bindings describe the Tauri command payloads. The
[shared conversation schema](rio-shared-conversation-v1.schema.json)
owns the Rio transport envelopes. The separate local DCS editor command
uses `DcsPromptPair` from `crates/kiki-desktop-contracts/src/settings.rs`
and its generated TypeScript binding.

Desktop deployment and fixture presentation types are code-originated:
`crates/kiki-desktop/src/bootstrap.rs` owns `DeploymentMode` and
`BootstrapSnapshot`; `crates/kiki-desktop/src/client.rs` owns `ClientSnapshot`, including its inline `TranscriptEntry` and
`TranscriptRole` types. `crates/kiki-desktop/src/audio_status.rs` owns
`AudioStatusSnapshot` and its inline observation enums for passive local iOS
audio metadata; it is not a Rio wire message or media authorization.
Their generated TypeScript mirrors live in `desktop/src/contracts/`. These are
Tauri UI DTOs, separate from native-client protocol messages.

The Rust supervisor owns `RioPreferences` and `RioVoiceStatus`. Their generated
mirrors describe the Rio preferences edited in Windows Integration Settings
and the observed launch readiness shown on Dashboard. The credential file path is a preference, and the
credential stays with the Rio adapter.

The Rust `NativeOwnedEffectRequest` and `NativeOwnedEffectReservation` types
own the scoped WebView voice command. The [native client IPC guide](../docs/ipc/native-client.md#webview-voice-effects)
describes admission and cleanup. The Rust `ConfirmationOperation` enum in
`crates/kiki-desktop-contracts/src/client.rs` owns the paired Rio settings
request and exports its TypeScript mirror through the same ts-rs roots.

`client.rs` also owns `NativeStateIdentity`, `NativeStateSubscription`,
`NativeStateEnvelope` and `NativeStateInvalidation`, registered through the same
ts-rs roots. The native Tauri observation bridge uses these DTOs and preserves
the existing ClientSnapshot shape. The
[administration/state guide](../docs/ipc/integration-admin.md#native-desktop-and-mobile-observation)
owns ordering, source replacement and invalidation semantics; these DTOs do not
change the Rio protocol or authorize media.

The [shared Feedback contract](rio-shared-conversation-v1.schema.json)
uses the [Rio serializer](../kiki-rio/internal/voice/feedback_store.go) for
immutable record IDs, UTC times and exact Markdown. The
[wire rules](../docs/ipc/rio-voice-v3.md#feedback-outbox) define the
`kiki-feedback-*` formats for text, title, byte limits, cursor and time.
The [fixtures](fixtures/rio-shared-conversation-v1.json) include the original
bytes and separate voice status key.

The [feedback types](../crates/kiki-desktop-contracts/src/feedback.rs) own the
generated desktop action, summary and reply shapes. The [main-window command](../crates/kiki-desktop/src/feedback.rs)
binds each operation to the current attachment. The [worker](../crates/kiki-desktop/src/client_feedback.rs)
checks response identity and hashes decoded Markdown before display.
The [paired Integration stream](../crates/kiki-desktop/src/integration_protected_rio.rs)
binds the [runtime callback](../crates/kiki-runtime/src/protected_rio_transport.rs)
to Rio's authenticated identity for voice turn keys and private receipts.
[External intake](../docs/tools/feedback-publication.md) preserves those bytes.

The [Markdown inspector types](../crates/kiki-desktop-contracts/src/markdown_inspector.rs)
own the source, command, and private view shapes for the desktop Tauri bridge.
The desktop ts-rs roots export those shapes and their dependencies. The
[native inspector guide](../docs/getting-started.md#private-markdown-summaries)
describes granting access, freshness, and revocation.

`crates/kiki-runtime/src/configuration.rs` owns configuration resource, snapshot,
update, commit, per-field application and credential-status DTOs. Its Settings
and PTT dependencies remain owned by runtime settings/PTT types. The optional
runtime `typegen` feature exports these actual types through the desktop ts-rs
roots into `desktop/src/contracts/`; UI adapters do not maintain parallel field
interfaces. Storage generation metadata is private to the runtime codec and is
excluded from domain documents. Configuration commit fields carry detailed native
application state; the administration envelope's commit is its conservative
summary, with detail carried in the configuration state projection.

The private Windows Frontend activation records are owned by the Rust codec in
[`windows/wire.rs`](../crates/kiki-runtime/src/application/frontend_activation/windows/wire.rs);
its native adapter tests exercise the bounded request and reply. The macOS
JSON schema remains authoritative for the separate macOS format.

The [settings session types](../crates/kiki-runtime/src/application/settings_session.rs)
own the opaque session, temporary lease, action, read result and outcome shapes for the
desktop settings bridge. [SettingsPresentationVisibility](../crates/kiki-desktop/src/settings.rs)
owns the scoped main-window presentation event. The desktop ts-rs roots export
both surfaces and their dependencies into `desktop/src/contracts/`. The
[administration guide](../docs/ipc/integration-admin.md#temporary-resources-and-lifecycle)
describes session admission and retirement.

The Windows Integration CLI's format-1 JSON output is code-originated:
`StatusOutput` in
[`integration_cli.rs`](../crates/kiki-desktop/src/integration_cli.rs) owns its field
names. It is a script stdout result, separate from administration wire envelopes,
with no generated Tauri/TypeScript mirror. Its invocation and value meanings are
documented in the [CLI guide](../docs/tools/integration-lifecycle-cli.md).

### Consumer-facing data contracts

[`flight-note-transfer-v1.schema.json`](flight-note-transfer-v1.schema.json)
owns the portable retained-note envelope and its decoded payload between Rio
and Integration. Both codecs verify the UTF-8 payload digest and check
custody, unique record identities and stored sortie order before committing.
The same [transfer fixture](fixtures/flight-note-transfer-v1.json) is consumed
by both codecs. See the [transfer procedure](../docs/tools/integration-flight-notes.md).

[Memory transfer v1](memory-transfer-v1.schema.json) owns the offline
typed preference queue envelope and payload. Go Rio and the native memory
CLI use it to transfer writer custody. The [migration runbook](../docs/tools/kiki-cli-memory.md)
owns the operator procedure. Contract validation checks the
[synthetic lost-ack export](fixtures/memory-transfer-v1.json). This file
format has no UI bindings.

[`frontend-activation.schema.json`](frontend-activation.schema.json) owns the
private macOS Frontend activation descriptor and Show request/reply. These
shapes stay in the native adapter and have no TypeScript mirror. Contract
validation checks the JSON shapes. The Runtime adapter tests check framing,
custody, authentication and deadlines with local peers. See
[Frontend activation](../docs/specs/application-roles-and-lifecycle.md#app-01--explicit-roles-and-activation).

[`integration-admin.schema.json`](integration-admin.schema.json) owns the
administration v5 wire envelopes for matched Integration and Frontend peers,
  including scoped settings leases, Windows lifecycle commands/status, and the
  authenticated per-instance retirement-event metadata.
[`integration-admin-profile.json`](integration-admin-profile.json) owns the
protocol version, transport selection, and finite operational budgets. The
macOS and Windows products use their private local endpoints. Existing domain owners validate
their typed payloads. Desktop settings commands use separate Rust-owned types
and their generated TypeScript bindings. The existing
`validate:contracts` command checks both directions of the wire schema.
Implementing owners qualify actual peers, admission, ordering, and platform
security. See [local administration](../docs/ipc/integration-admin.md).

[`context.schema.json`](context.schema.json) owns version-1 observed mission
lifecycle, mission/player Binding, atomic snapshot, context-event and shared
query/result and radio-sync envelopes. Its `kiki-context-identifier` format
asserts the 128-UTF-8-byte identifier bound; consumers register that format.
The ordinary JSON contract generator emits Rio/desktop mirrors. Core types in
`kiki-core::mission_context` conform to this schema; the reducer, HTTP/SSE and
queued-transport tests verify runtime admission and publication. Query-family
implementations remain with their owning modules; a shared envelope does not
advertise an implemented query. See [Core–Rio IPC](../docs/ipc/core-rio.md#observed-mission-context).

The mission query/result variants are implemented by
`crates/kiki-api/src/mission_query.rs`; its schema-checked fixtures cover bounded
excerpts and mission/revision-scoped cursor continuity. The reference projection
is reconciled with observed slot/coalition authorization in `world_model/`,
independently of cockpit validity. The legacy briefing response remains a
compatibility surface and supplies no version-1 freshness authority.

Radio history and replay are implemented by `kiki-core::transcript::radio` and
the authenticated Core HTTP/context-event paths. Their production tests validate
records and responses against these existing definitions; no separate radio
schema or reinterpretation of `transcripts-response.schema.json` is introduced.

[`dcs-producer.schema.json`](dcs-producer.schema.json) owns the version-1
Export bridge handshake, producer envelope and owner registration/control
shapes. Its `kiki-dcs-identifier` format is a required assertion of the
128-UTF-8-byte identifier bound; validators must register it rather than ignore
unknown formats. `kiki-dcs::producer` implements the wire codec and owner-channel
admission primitives, with schema/codec and transport-boundary tests in
`crates/kiki-dcs/tests/producer_bridge.rs`. There is no TypeScript mirror: the
defined bridge endpoints are Lua/Rust, with no Rio/web consumer. Export/panel
producers and the Lua adapter use observed-session registrations, capture/frame
metadata and typed admission. This is not a guarantee of original opaque native
callback provenance. See the
[integration transition](../docs/ipc/vaicom-dcs-udp.md#producer-bridge-transition).

Its reference-publication definition owns bounded source-family replacement and
availability; row properties reference the context schema's fixed-reference
semantics. Core adds the result provenance/revision and performs
[source and geometry qualification](../docs/ipc/core-rio.md#fixed-references-and-relative-geometry).
Schema/codec tests register the context schema when validating producer references.

Authoritative artifact: the JSON Schema or data file in this directory. Members: every `*.schema.json` at this level, every schema under `schemas/`, the intent catalog and grammar data under `intents/` other than the `_example.json` template (see [intents/README.md](intents/README.md)), per-aircraft definitions under `aircraft/`, terrain data under `terrain/`, and the data files `checklists.json`, `blocked-reasons.json`, `intent-export-metadata.json`, `intent-ux.json`, `tool-contract.json`, and `rio-audio-output-v1.json`. Where a schema and a data file are paired (`checklists`, `intent-ux`, `fallback-audio`), the schema is authoritative for the shape and the data file for the content; the root `validate:contracts` command checks each pair. Generated Rust and TypeScript enums and types come from `scripts/codegen/` and are build outputs. Where a Rust type also implements one of these shapes, the schema is the contract and the Rust type conforms to it.

Generated control and state wire versions have four independent owners: [`tool-contract.json`](tool-contract.json)
`version` for handshake and tool envelopes,
[`stream-frame.schema.json`](stream-frame.schema.json) `$defs.schemaVersion.default`
for outer SSE frames,
[`dcs-bios-delta.schema.json`](dcs-bios-delta.schema.json)
`properties.version.default` for nested DCS-BIOS deltas, and
[`unified-state.schema.json`](unified-state.schema.json)
`properties.version.default` for unified state. `scripts/codegen/generate-enums.js`
translates those owner values into the generated Core and fixture constants. These
wire values are independent of application and package versions.

[`rio-audio-output-v1.json`](rio-audio-output-v1.json) owns the independent
identified-output media version, binary profile and bounds;
[`rio-audio-output.schema.json`](rio-audio-output.schema.json) owns its strict
JSON envelopes. The existing handshake version remains owned by
`tool-contract.json`. Shared generated binary fixtures are exercised by both
codecs; Rio contract validation checks the schema. Endpoint ordering and
lifecycle remain runtime responsibilities.

`intent-ux.json` holds curated utterances. `intents/` is authoritative for intent
ids. `scripts/validate-intent-contracts.mjs` checks that the ids and triggers in
this file resolve against the catalog.

The [Core HTTP tool schema](core-tools-http.schema.json) owns the catalog
response and invocation request for the [local Core tool endpoints](../docs/ipc/core-rio.md#local-core-tool-discovery-and-invocation).
Tool entries reuse the shared conversation descriptor. Core supplies the
available entries and validates the binding at invocation.

`checklist-action.schema.json` owns the strict action object for checklist tool requests. `tool-request.schema.json` conditionally applies it to canonical `CHK.*` and legacy `CHECKLIST.*` envelopes; checklist content remains owned by `checklists.json`.

[Rio voice v3 schema](rio-voice-v3.schema.json) and [profile](rio-voice-v3.json) define the proposed Kiki Rio v3 wire contract. The [IPC guide](../docs/ipc/rio-voice-v3.md) describes admission and reconnect ordering.

[Rio shared conversation schema](rio-shared-conversation-v1.schema.json) owns
the protected initial exchange, General settings, ordered conversation messages, and the
`scoped-relay/1` publication, observation proof and activity state shapes. The
[IPC guide](../docs/ipc/rio-voice-v3.md#protected-shared-conversation) owns the
recovery and restart ordering. There are no generated mirrors.

[Rio local lifecycle schema](rio-local-lifecycle.schema.json) owns the versioned
host-local management messages in each direction. The [IPC guide](../docs/ipc/rio-local-lifecycle.md)
owns transport admission, ordering and process observation. The existing Rio
contract validator checks its examples. There are no generated mirrors.

[Rio protected pairing schema](rio-protected-pairing.schema.json) owns the TCP
enrollment and reconnect messages exchanged before [Rio voice v3](../docs/ipc/rio-voice-v3.md#protected-entry).
The Rio contract validator checks both directions. There are no generated mirrors.

`native-client.schema.json` owns the implemented shared v2 desktop–Rio JSON messages,
including DCS, General and Training mode reporting and optional Training
transcript display roles. Role-bearing transcripts require updated peers; strict
older clients reject the additional property. Training extends the enum;
older clients reject it before media, while the fixed v2 media profile is retained.
`native-client-v2.json` owns its supported version, shared audio profile and wire
limits, plus Unix-only transport/path settings. `remote-client-v2.json` is a
consumer-facing data contract owning TCP binding defaults and explicit
plaintext/operator-managed-network trust metadata. It references the shared
profile without duplicating messages, version, audio or bounds. The
[remote guide](../docs/ipc/remote-client.md) owns network setup and access.
`scripts/contracts/validate-remote-client-contract.cjs`, invoked by `validate:contracts`,
checks the remote metadata and its shared-profile reference. No generated wire
mirror changes for the TCP binding. Directional `NativeClientMessage` and
`NativeServerMessage` types
in Rio and desktop `generated-types.ts` are generated from the schema definitions
by `scripts/codegen/generate-types.js`; codecs remain authoritative for runtime
conditional validation.
These are consumer-facing data contracts. The stateless Rio and desktop codecs
load them for directional validation, bounded serialization and framing.
The [local client IPC guide](../docs/ipc/native-client.md) owns ordering and lifecycle
semantics and the required codec/allowlist formats. The existing
`npm run validate:contracts` command compiles this schema, exercises
[`fixtures/native-client.json`](fixtures/native-client.json) and checks the profile
wire bounds. Codec tests beside `crates/kiki-desktop/src/native_client.rs` run the shared
fixtures through the client receive and send APIs. Runtime consumers own admission checks and behavioral tests.

The F-14 [gauge reconstruction profile](aircraft/f-14/gauge-reconstruction.json)
is consumer-facing data for `kiki-dcs::dcs_bios::reconstruction`. Its Rust loader
and module tests verify the source guards, output domains and coverage. The
version-2 profile owns runtime mappings, exact output definitions, source identity,
applicability guards and consumer-facing qualifications. Repeated qualifications
are referenced by stable IDs without changing published reasons. Investigation
narratives, derivations and validation evidence live in the separate
[F-14 evidence data](../docs/knowledge/f14-gauge-evidence.json), joined by stable
channel/source IDs. That knowledge artifact is checked by provenance tests but
is not loaded by the runtime. The older gauge LUT file holds unverified
configuration estimates. The telemetry payload schema owns the shared `GaugeSnapshot` wire definition;
`unified-state.schema.json` references it, and normal contract codegen emits the
Rio/desktop types. Runtime publishes records separately from BIOS and Lua maps.

The context schema's `position` definition also owns the WGS84 shape used by
`lua.ownship_position`. Telemetry owns the nullable normalized magnetic-heading
field; unified state references those telemetry properties rather than defining
another position/heading contract. Ownship availability and Binding semantics
are described in [Core–Rio IPC](../docs/ipc/core-rio.md#ownship-reads).

The [cockpit catalog schema](cockpit-catalog.schema.json) owns version-1
read-only catalog pages and the request definition. Its generated TypeScript
mirror is included in the ordinary contract generation output. The F-14
[reviewed metadata map](aircraft/f-14/cockpit-metadata.json) owns explicit
identifier/output-index seat and system membership; its strict DCS adapter
loader and tests check those entries against the loaded BIOS catalog and
reconstruction semantics. It does not authorize command execution or replace
the gauge profile's source qualification. The shared
[catalog fixture](fixtures/cockpit-catalog.json), positive/negative AJV checks
in Rio contract validation, and Rust production-page/schema tests verify the
wire contract. Endpoint and continuation semantics live in
[Core–Rio IPC](../docs/ipc/core-rio.md#qualified-read-only-cockpit-catalog).

### Generated verification artifacts

Authoritative artifact: the generator or the schema the artifact instantiates. `fixtures/` holds the binary wire fixtures and the fallback metadata frame that `fixtures/gen_fixtures.ps1` writes from the wire format recorded in [fixtures/README.md](fixtures/README.md) and `fixtures/manifest.json`. Rust codec tests and the JavaScript contract validator check the committed wire bytes. The same folder holds sample JSON payloads (`capabilities-catalog.json`, `capability-*.json`, `stream-frame-*.json`) and `unified-state-full.json`, produced by the Rust test in `crates/kiki-api/src/server.rs`. Run `npm run validate:contracts` to verify these payloads against the schemas. The independent CI `unified-state-fixture` job delivers the current-run payload and its provenance to `typescript-tests` and `contract-validation`; see [CI artifact custody](../docs/ci/pipeline-architecture.md#job-topology). Missing or mismatched artifacts fail consumption without Linux regeneration. `fallback-audio-example.json` at the top level is a hand-maintained instance of `fallback-audio.schema.json` checked the same way. These verify agreement between implementations and are never edited to make a test pass.

`fixtures/unified-state-provenance.json` is ignored generated verification
metadata owned by the producer and validator in
[`unified-state-artifact.cjs`](../scripts/unified-state-artifact.cjs).
That helper owns its shape and current-run payload binding; it is not a runtime
wire schema. Artifact-mode readers enter through
[`prepare-unified-state-fixture.cjs`](../scripts/prepare-unified-state-fixture.cjs)
and verify the pair against independently supplied checkout expectations before
Rio tests or contract validation consume the payload. This registry identifies
the owner and consumers; the helper remains authoritative for the format.


`fixtures/native-client.json` also belongs to this generated-verification tier.
It is a hand-maintained set of positive and negative message instances; the
native-client schema/profile and their required formats remain authoritative.
`scripts/contracts/validate-native-client-contract.cjs`, invoked by `validate:contracts`,
checks these fixtures and profile/schema consistency. The instances verify the
intended contract and do not independently define it. The codec tests provide
runtime evidence for stateless wire parsing and serialization only.

### Test fixtures that are not contracts

No artifact under `contracts/` is in this tier. Test-only inputs that define no surface stay beside the tests that use them (for example `crates/kiki-desktop/src/tests/fixtures/`) and are not registered. The tier is listed so that such a file, if it is ever placed under `contracts/`, is classified here rather than mistaken for a contract.

### External data-contract mirrors

Authoritative artifact: the upstream project. DCS-BIOS control definitions are loaded at runtime from the user's DCS installation (`crates/kiki-dcs/src/dcs_bios/resolve.rs`) and are not copied here; the `third_party/dcs-bios` submodule supplies the same upstream JSON for tests and developer tooling; VAICOM protocol descriptions live in [docs/knowledge/](../docs/knowledge/README.md) and the [VAICOM adapter docs](../crates/kiki-dcs/src/vaicom/README.md) as Kiki-authored knowledge about an external system. Mirrors are updated by pulling upstream, never by local edits.

### Repository-internal boundaries

Not contracts. Crate public APIs, the `WorldModel`, and the `ControlCatalog` trait are internal boundaries owned by their module docs and `docs/arch/`. They are listed here only so that nobody registers them as contracts.

## Rules

- One authoritative artifact per shape. Consumers, generated code, and prose link to it and do not restate its fields.
- Generated outputs are committed only where a repository check diffs them against a fresh generation: `npm run generate:contracts -- --check` at the repository root regenerates and diffs the JSON-schema outputs, and `npm run validate:tsrs` freshly exports and checks the Rust-derived artifacts in private staging; the committed copy is a convenience, not a source of truth. `fixtures/unified-state-full.json` is ignored rather than committed: local consumers generate it with the Rust producer, while CI consumers receive the required current-run artifact described above.
- A shape that moves between tiers (for example from a hand-written schema to a `ts-rs` export) updates this registry, `docs/arch/contracts.md`, and the decision record for the topic in the same PR.
- The checks enforce the same-PR update rule only for the artifacts their own input lists name: the schema list in `scripts/codegen/generate-types.js`, the data files `scripts/codegen/generate-enums.js` reads, the schema and instance pairs in `scripts/contracts/validate-contracts.js`, the catalog and `intent-ux.json` in `scripts/validate-intent-contracts.mjs`, the Rust export-root registry and its recursively emitted dependencies, and the schemas a Rust or Rio test compiles. Any other artifact is verified by review under the documentation checklist. To see what loads an artifact, run `git grep -l <filename> -- ':!contracts' ':!*.md'` from the repository root; a result that is only a comment is not a reader.
