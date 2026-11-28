# Kiki Rio delivery

> **Status:** Active
> **Affected areas:** Kiki Rio, Integration, Frontend and the shared voice contract

## Goal

Let pilots speak with Rio in the cockpit or from Frontend, then move an ongoing
conversation to another paired device. Both apps need working provider paths
before the standalone service can become the default.

## Current Status

A v3 test client can open a loopback conversation,
exchange PCM with a deterministic provider, acknowledge playback and end the
conversation. The standalone Go service builds and passes its tests on Windows and macOS. The published
[wire contract](../ipc/rio-voice-v3.md) also describes scenarios that still
need client implementations. The existing v2 service remains the default.

## Voice migration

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
Implement local Kokoro speech synthesis for the Fallon drill on Windows with an
NVIDIA GPU. If GPU initialization or synthesis fails, report the cause and mark
Training voice unavailable without starting CPU synthesis. The [behavior and acceptance scenarios](../specs/shared-rio-conversation.md)
cover pairing, reconnect, activity recovery and device commands.

## Exit Criteria

Both clients use the standalone service through their normal launch paths and
preserve their supported conversation modes. Paired clients pass the
[shared-service acceptance scenarios](../specs/shared-rio-conversation.md#acceptance-scenarios),
including voice handoff, activity recovery and device-owned command execution.
On a Windows NVIDIA PC, verify that Kokoro synthesizes audible
Fallon drill speech on the GPU and that PTT interrupts playback. Exercise GPU
initialization and synthesis failures. Both leave Training voice unavailable
without starting CPU synthesis.

## Closeout Rule

Record the supported configurations and their limits in the service, IPC and
client documentation. Update the roadmap index and retire this plan once its
exit criteria are met.

## Future work

A future avatar can advertise a video capability. Rio can coordinate WebRTC
signaling while a renderer supplies video to the viewer. That work has no
bearing on voice migration acceptance.
