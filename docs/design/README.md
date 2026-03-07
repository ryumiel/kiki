# Design

This bucket is a legacy transitional area for docs that have not yet been
reclassified into their steady-state homes. Keep files here only when they are
inherited legacy material or when a bounded cleanup needs short-term staging
before final placement.

New durable docs should land by scope in `docs/arch/`, `docs/specs/`,
`docs/adr/`, `docs/roadmap/`, `docs/archive/`, module docs, or
`docs/knowledge/` only when the topic is Kiki-authored external integration
knowledge. The intended steady state is that most durable material leaves this
bucket, making `docs/design/` small or empty rather than a default planning
area.

## Current Docs

- [jester-deep-integration.md](jester-deep-integration.md) — active Jester
  follow-up design work for deeper direct-command coverage and remaining
  runtime cleanup.
- [livekit-voice-agent.md](livekit-voice-agent.md) — planned LiveKit and xAI
  realtime voice agent integration.
- [speech-grammar-addressing-policy.md](speech-grammar-addressing-policy.md)
  — proposed recipient-addressing policy for speech grammars.
- [speech-grammar-addressing-policy-implementation-notes.md](speech-grammar-addressing-policy-implementation-notes.md)
  — migration notes and repo-alignment gaps for the addressing policy.
- [structured-commands.md](structured-commands.md) — in-progress universal
  structured voice command parsing design.
- [vosk-health-check.md](vosk-health-check.md) — partially implemented speech
  health and pilot-feedback follow-up.

## Placement Rules

- Promote current chosen system-level or cross-module architecture into
  `docs/arch/`.
- Move intended product behavior and acceptance criteria into `docs/specs/`.
- Move accepted durable decisions into `docs/adr/`.
- Move repo-authored external integration knowledge into `docs/knowledge/` or
  module docs.
- Move milestone-level direction into `docs/roadmap/`.
- Move completed or superseded plans into `docs/archive/`.
- Move deprecated feature-design docs into `docs/archive/` once they stop guiding active work but still retain historical value.
- Do not land new docs here by default.
- Do not use this bucket as a live task tracker or a permanent general plan bucket.
- Update [../MAP.md](../MAP.md) in the same change when files move.
