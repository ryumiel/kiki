# Design

This bucket is a retiring repo-local cleanup area. It is no longer part of the
target documentation model and is closed to new entries.

Do not add new files here. When touching a file in this directory, either
reclassify it into its steady-state home or delete it after extracting any
durable content into owned docs.

New durable docs should land by scope in `docs/arch/`, `docs/specs/`,
`docs/adr/`, `docs/roadmap/`, module docs, or
`docs/knowledge/` only when the topic is Kiki-authored external integration
knowledge. The intended steady state is that this directory disappears once the
remaining files are reclassified or deleted.

## Current Docs

- [livekit-voice-agent.md](livekit-voice-agent.md) — planned LiveKit and xAI
  realtime voice agent integration.

Most previously active files in this bucket were already promoted into module-
local owning docs or otherwise retired once implementation landed. Keep this
directory shrinking rather than treating it as a second canonical doc tree.

## Placement Rules

- Promote current chosen system-level or cross-module architecture into
  `docs/arch/`.
- Move intended product behavior and acceptance criteria into `docs/specs/`.
- Move accepted durable decisions into `docs/adr/`.
- Move repo-authored external integration knowledge into `docs/knowledge/` or
  module docs.
- Move milestone-level direction into `docs/roadmap/`.
- Extract any durable rationale from completed or superseded plans into owned
  docs, then delete the stale standalone plan.
- Extract any lasting constraint from deprecated feature-design docs into
  `docs/arch/`, `docs/adr/`, module docs, or `docs/knowledge/` as appropriate,
  then delete the stale design doc.
- Do not add new files here.
- Do not use this bucket as a live task tracker or a permanent general plan bucket.
- Update [../MAP.md](../MAP.md) in the same change when files move.
