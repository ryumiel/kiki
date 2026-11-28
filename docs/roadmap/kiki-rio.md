# Kiki Rio delivery

## Voice migration

The first v3 slice is complete. A test client can open a loopback conversation,
exchange PCM with a deterministic provider, acknowledge playback and end the
conversation. Go builds and tests on Windows and macOS. The published
[wire contract](../ipc/rio-voice-v3.md) also describes scenarios that still
need client implementations. The existing v2 service remains the default.

| Order | Outcome | Evidence needed to advance |
| --- | --- | --- |
| 1 | Kiki Rio handles existing provider sessions. | Grok and OpenAI each complete real audio, interruption, history correction and subsequent speech. Check existing modes, tools, configuration, credential custody and supervisor lifecycle against the current service. |
| 2 | Integration uses v3 with Frontend closed. | On Windows, operate Start/End in VR, direct PTT, local recognition, fallback, context, playback interruption and reconnect with both providers. Retire the old cockpit audio paths after those checks. |
| 3 | Frontend uses the same contract. | Exercise the supported General, DCS and Fallon routes, controls, transcripts and outcomes on the applicable platforms. Verify editable prompts on both apps and the existing Apple voice paths. |
| 4 | The standalone service becomes the default. | Launch the tested executable through the normal app entry points after both clients preserve their supported behavior. Keep the v2 executable available during migration. |

For the migration, each app stores its own General and DCS User Profile and AI
Persona. The user explicitly starts a conversation. The app sends the selected
pair once at Start. Validate each field against the wire profile. Empty fields
preserve defaults, edits apply at the next Start, and Training retains its
lesson instructions. Verify provider instructions and one spoken reply on each
supported route. Keep prompt contents out of diagnostics and history.

## Shared service

After the voice migration, deliver paired Windows and Mac hosts on the same
machine or LAN, one shared conversation, explicit voice handoff, and recovery
without automatic replay. Then deliver activities and device-provided commands.
Windows local Training speech requires NVIDIA acceleration; qualify it with DCS
running. The [behavior and acceptance scenarios](../specs/shared-rio-conversation.md)
cover pairing, reconnect, activity recovery and device commands.

A future avatar can advertise a video capability. Rio can coordinate WebRTC
signaling while a renderer supplies video to the viewer. That work has no
bearing on voice migration acceptance.
