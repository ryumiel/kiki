# Design

This bucket holds active feature design docs and implementation plans that are
not yet stable enough to promote into `docs/arch/`, `docs/specs/`,
`docs/adr/`, or `docs/archive/`.

## Active Docs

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

- Promote stable implemented cross-cutting architecture into `docs/arch/`.
- Move accepted durable decisions into `docs/adr/`.
- Move completed or superseded plans into `docs/archive/`.
- Move deprecated feature-design docs into `docs/archive/` once they stop guiding active work but still retain historical value.
- Update [../MAP.md](../MAP.md) in the same change when files move.
