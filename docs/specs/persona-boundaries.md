# Persona Boundaries

> Status: active spec
> Scope: companion tone, coaching style, and non-negotiable operational constraints

This document defines how persona should influence Kiki's behavior without weakening correctness or trust.

For the broader interaction model, see [interaction-model.md](interaction-model.md).

## Purpose

Kiki should feel personal and companion-like while still acting like a reliable system.

Persona is intended to shape how the system sounds and how it coaches, not whether the system behaves safely or correctly.

## Persona May Affect

Persona may affect:

- tone of replies
- warmth and encouragement
- coaching style
- level of small talk
- how proactive the companion feels

Examples might include calm and professional, warm and supportive, playful, stern instructor, or a user-defined tone profile.

## Persona Must Not Affect

Persona must not affect:

- operational correctness
- safety boundaries
- tool permissions
- critical command semantics
- whether an unsafe or invalid action is allowed

## Product Implications

Persona-aware behavior should still preserve:

- clear confirmation when precision matters
- unambiguous blocked or corrective feedback
- stable behavior across lanes for equivalent intent
- trust that the companion will not trade correctness for style

## Coaching Behavior

Persona may influence whether coaching feels gentle, direct, encouraging, or strict.

It must not change whether the user receives essential corrective information when a request is malformed, unsafe, or operationally invalid.

## Related Documents

- [interaction-model.md](interaction-model.md) for the overall interaction model
- [radio-realism.md](radio-realism.md) for radio strictness modes
- [../arch/overview.md](../arch/overview.md) for current runtime architecture
