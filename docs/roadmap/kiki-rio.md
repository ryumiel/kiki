# Kiki Rio delivery

## Voice migration

A v3 test client can open a loopback conversation,
exchange PCM with a deterministic provider, acknowledge playback and end the
conversation. The standalone Go service builds and passes its tests on Windows and macOS. The published
[wire contract](../ipc/rio-voice-v3.md) also describes scenarios that still
need client implementations. The existing v2 service remains the default.

| Order | Outcome | Evidence needed to advance |
| --- | --- | --- |
| 1 | Implement the Grok and OpenAI adapters, DCS tool dispatch through Integration, and the existing Fallon drill in Kiki Rio. | On each provider, exchange live audio, interrupt a reply, verify the history correction and continue speaking. Check modes, tools, configuration, credential custody and supervisor lifecycle against v2. Use comparable response time, memory use and CI cost measurements before claiming a performance improvement. |
| 2 | Integration uses v3 with Frontend closed. | On Windows, use Start/End in VR with each provider. Verify direct PTT, local recognition, fallback, utterance context, playback interruption and reconnect. Exercise the replacement path alone with Grok and OpenAI before retiring the old cockpit audio paths. |
| 3 | Frontend uses the same contract. | Exercise the supported General, DCS and Fallon routes, controls, transcripts and outcomes on the applicable platforms. Verify editable prompts on both apps and the existing Apple voice paths. |
| 4 | The standalone service becomes the default. | Launch the tested executable through the normal app entry points after both clients preserve their supported behavior. Keep the v2 executable available during migration. |

During migration, each app stores a User Profile and an AI Persona for each of
its General and DCS routes. The user explicitly starts a conversation. The app sends the selected
pair once at Start. Validate each field against the wire profile. Empty fields
preserve defaults, edits apply at the next Start, and Training retains its
lesson instructions. Verify provider instructions and one spoken reply on each
supported route. Keep prompt contents out of diagnostics and history.

## Shared service

After voice migration, users can pair clients with a Windows or Mac host on
the same machine or LAN. Clients share one conversation, transfer voice on
request and reconnect without replaying earlier exchanges. Then deliver activities and device-provided commands.
Implement NVIDIA-accelerated local Training speech on Windows and exercise it
with the existing Fallon drill while DCS runs. This work can proceed when the
Windows hardware is available. If GPU initialization or synthesis fails, report Training voice as
unavailable. The [behavior and acceptance scenarios](../specs/shared-rio-conversation.md)
cover pairing, reconnect, activity recovery and device commands.

A future avatar can advertise a video capability. Rio can coordinate WebRTC
signaling while a renderer supplies video to the viewer. That work has no
bearing on voice migration acceptance.
