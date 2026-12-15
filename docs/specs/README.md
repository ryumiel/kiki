# Specs

This folder holds durable product and domain behavior specifications for Kiki.

Start here when you need intended product behavior, interaction rules, or domain expectations rather than runtime topology or implementation ownership.

For system architecture, see [../arch/overview.md](../arch/overview.md). For contracts, see [../../contracts/](../../contracts/).

## Start Here

| Document | Scope |
| --- | --- |
| [application-roles-and-lifecycle.md](application-roles-and-lifecycle.md) | intended Frontend/Integration/Rio roles, configuration custody, lifecycle and media isolation |
| [feedback.md](feedback.md) | shared Rio Outbox, existing local reports and private summaries |
| [desktop-ui-workflows.md](desktop-ui-workflows.md) | shared desktop Audio/PTT settings behavior and recovery |
| [interaction-model.md](interaction-model.md) | core product interaction model, context-first behavior, lane selection, and VR-first rules |
| [radio-realism.md](radio-realism.md) | radio realism modes and how they shape accepted phrasing and coaching |
| [persona-boundaries.md](persona-boundaries.md) | persona goals, allowed style variation, and non-negotiable safety boundaries |
| [comms-intents.md](comms-intents.md) | comm intent and checklist spec entry point |
| [native-client-voice-session.md](native-client-voice-session.md) | intended Kiki desktop client mode, Start/End, PTT, ownership, playback, reconnect and action outcomes |
| [Shared Rio conversation](shared-rio-conversation.md) | Shared voice, activity selection and recovery on reconnect. |
| [Rio Memory sources](rio-memory-sources.md) | proposed source grants, versioned Markdown reads and Primary recall |
| [general-voice-chat.md](general-voice-chat.md) | intended same-Mac general voice conversation without Core, DCS, or action tools |
| [system-actions.md](system-actions.md) | system actions behavior spec |
| [radio-training.md](radio-training.md) | local drill behavior, evaluation, and lifecycle |
| [radio-training-fallon-departure.md](radio-training-fallon-departure.md) | self-contained Fallon lesson, model exchange, and readback checklist |
| [radio-training-transition.md](radio-training-transition.md) | proposed Rio lesson ownership and cutover checks |
| [remote-client-voice-session.md](remote-client-voice-session.md) | LAN-only iOS client behavior, physical qualification gates and user-managed wider access |
| [World Model observations](world-model-observations.md) | Shared DCS samples, recovery and virtual clock cases for Core and Rio |

## Notes

- Keep product and domain behavior here.
- Put system shape, runtime topology, and cross-module architecture in [../arch/](../arch/).
- Put machine-readable interfaces in [../../contracts/](../../contracts/).
