# Desktop settings workflows

## Purpose and scope

The shared desktop settings workflow makes Integration runtime Audio and PTT
configuration editable from either host. This spec owns the presentation and
recovery behavior; [application roles and lifecycle](application-roles-and-lifecycle.md)
owns target authority and temporary-action lifecycle. Native configuration types,
validation, persistence and application remain authoritative in
[configuration.rs](../../crates/kiki-runtime/src/configuration.rs) and the
[settings types](../../desktop/src/contracts/Settings.ts).

## Requirements

- **Integration navigation:** Windows Integration exposes Audio & speech, Push-to-talk, AI provider,
  DCS World, VR overlay and Services & startup in the sidebar. Audio & speech includes recognition
  confidence and the speech session timeout. DCS World contains folder detection and both folder
  paths. VR overlay groups widget enablement, placement, appearance, accessibility, sound cues and
  temporary previews. Leaving the section requests preview retirement. Services & startup includes
  startup preferences, the runtime restart action and environment overrides under Advanced.
  Switching sections retains unsaved edits and field errors. Launch Readiness focuses its target
  in the corresponding section. Shared Save names each pending field and its section. Aircraft
  bindings, environment overrides, provider Apply and credentials retain independent writes.
- **AI provider:** Dashboard reports the observed provider and launch readiness.
  Configure AI provider focuses the selector in Settings. Switching providers
  previews their saved or pending preferences. Apply commits the selected
  provider’s changes while preserving other drafts. A restart-relevant change
  replaces a running Rio once. A stopped Rio stays stopped. After partial failure
  the page rereads both settings owners and offers a read retry if either is
  unavailable. Saved configuration and observed service readiness are displayed
  separately. When activation is uncertain, the operator can restart a running
  Rio or start a stopped Rio. Opening service controls and returning preserves
  inactive provider drafts. Path-only Apply explains that running Rio restarts
  if its effective configuration changes. A Grok model spelling change that
  resolves to the same model saves without replacing Rio. If the owner reports
  a path that cannot confirm an interrupted reset, Settings retains the reset
  draft and shows the saved path. Check again rereads it. Use saved path adopts
  it without changing Rio. Key presence
  comes from the owning Integration credential store independently of readiness.

- **Draft:** Runtime settings are one complete revisioned draft and save. Audio,
  global PTT and unrelated settings remain accessible and retain untouched
  values. Invalid or incomplete input stays visible and dirty and blocks save;
  it must not submit a previous value. An explicit successful reload replaces
  both typed and raw edits, while a failed reload retains them. Stale or unknown
  save outcomes require explicit reconciliation before another save.
- **Audio:** Device selection saves only the authoritative discovered name or
  null for system default. A concrete default remains a concrete name. Existing
  unrepresentable names remain visible and unchanged; ambiguous or unmapped new
  selections are disabled. Refresh never changes the draft or starts media.
  Five volume controls accept finite fractional percentages from 0 to 100.
- **PTT:** Global bindings apply without aircraft context; aircraft bindings
  apply to the selected aircraft. Each TX slot may be absent or manually edited;
  removing one leaves the others unchanged. Native types and validators govern
  name, backend identity and button values. The saved enabled setting is not a
  flight kill switch.
- **Results:** Draft cleanliness, saved revision and application outcomes are
  separate facts. Results refer to the saved revision and remain visible during
  edits and reverts. Unknown outcome keys and unavailable details remain visible.
  Retry is an explicit complete revisioned save, never an automatic action.
- **Actions and context:** Microphone test, sample playback and binding capture
  use their existing admission, candidate review and cleanup owners. They do not
  save configuration implicitly. This client, selected Integration, global and
  aircraft contexts are identified separately. Audio tests identify the selected
  Integration as the device owner and retain distinguishing selection labels in
  feedback. Saved device names are not assumed to identify a test device.
  Refreshing sample choices announces that both selections must be made again;
  it does not play audio. Unsupported tests are explained before their controls.

## Acceptance and verification

Component and controller tests cover complete saves, invalid raw input, reload,
revision conflicts, unknown outcomes, owner replacement and candidate retirement.
Device tests distinguish opaque IDs, display labels and authoritative names,
including duplicate, unavailable and default choices. Browser checks exercise
both hosts, keyboard access and narrow modal layout. Passive preview and actual
host test graphs remain separate and excluded from production. Native owner tests
verify persisted application outcomes and explicit retry; mocked browser evidence
does not establish physical device operation.

## Evidence and agent context

The [desktop source tests](../../desktop/src/__tests__) and
native configuration tests own executable evidence for these requirements. The
source-owned contracts and validators prevail over examples and presentation.
Future work must preserve the single resource boundary and existing temporary
action owners. Before slicing new behavior, route this spec through readiness
review rather than treating this document as a tracker plan.
