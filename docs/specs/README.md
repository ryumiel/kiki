# Specs

This folder holds durable product and domain behavior specifications for Kiki.

Start here when you need intended product behavior, interaction rules, or domain expectations rather than runtime topology or implementation ownership.

For system architecture, see [../arch/overview.md](../arch/overview.md). For contracts, see [../../contracts/](../../contracts/).

## Start Here

- [interaction-model.md](interaction-model.md) — core product interaction model, context-first behavior, lane selection, and VR-first rules
- [radio-realism.md](radio-realism.md) — radio realism modes and how they shape accepted phrasing and coaching
- [persona-boundaries.md](persona-boundaries.md) — persona goals, allowed style variation, and non-negotiable safety boundaries
- [comms-intents.md](comms-intents.md) — comm intent and checklist spec entry point
- [system-actions.md](system-actions.md) — system actions behavior spec
- [ui/README.md](ui/README.md) — UI spec entry point for desktop UI, VR UI, data models, example payloads, and state behavior
- [ui/designer-handoff.md](ui/designer-handoff.md) — external designer handoff for the UI spec package

## Notes

- Keep product and domain behavior here.
- Put system shape, runtime topology, and cross-module architecture in [../arch/](../arch/).
- Put machine-readable interfaces in [../../contracts/](../../contracts/).
