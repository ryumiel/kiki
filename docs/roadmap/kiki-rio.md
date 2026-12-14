# Kiki Rio delivery

> **Status:** Active
> **Affected areas:** Kiki Rio, Integration, Frontend and the shared voice contract

## Goal

Let pilots speak with Rio in the cockpit or from Frontend, then move an ongoing
conversation to another paired device. The remaining work is qualification across supported combinations of
providers, devices and platforms.

## Why This Is A Roadmap Item

A single conversation crosses app, provider and device boundaries. Testing
one adapter cannot establish continuity when a pilot switches devices.

## Current Status

Desktop builds package the [Go service](../../kiki-rio/README.md). Frontend
and Integration use the [v3 protocol](../ipc/rio-voice-v3.md). Rio runs the
OpenAI and Grok adapters. Integration publishes verified Core capabilities,
and the native Training owner runs the Fallon drill. The deterministic CLI
default provides a keyless software check.

## Pilot-Visible Outcomes

A pilot can start a conversation in either app, interrupt playback and hand
voice to a paired device without losing the current conversation.

## Technical Enablers

The two delivery areas below use the same session and playback lifecycle.

### Voice migration

| Route | Remaining qualification |
| --- | --- |
| Provider sessions | Exchange live audio on each supported route, interrupt a reply, verify history correction and continue. Check credentials, configuration, recovery and supervisor shutdown. Compare latency, memory and CI cost before claiming improvements. |
| Integration with Frontend closed | Exercise Start and End in Windows VR, direct PTT, recognition, fallback, playback interruption and reconnect. Check utterance context with each provider. |
| Frontend | Verify controls, transcripts and outcomes for supported General, DCS and Training routes, including Apple audio paths. |
| Client prompts | Check DCS prompts at Start and [shared General edits](../specs/shared-rio-conversation.md#general-response-detail) on the next turn. Verify provider instructions and a spoken reply without logging prompt contents. Preserve Training instructions. |

### Shared service

Pairing, voice handoff, activity selection and device commands share one
conversation. Exercise the [acceptance scenarios](../specs/shared-rio-conversation.md)
on local and LAN connections, including reconnect without replay. Distinguish
software evidence from audible output on supported hardware.

## Key Risks / Unknowns

Software playback does not measure physical interruption latency. A working
provider route does not establish parity across devices or credentials.

## Dependencies

Use the [native client](../specs/native-client-voice-session.md) and
[Training qualification](../specs/radio-training.md#release-qualification)
criteria for device and lesson evidence.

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

## Non-Goals

A future avatar can advertise a video capability. Rio can coordinate WebRTC
signaling while a renderer supplies video to the viewer. That work has no
bearing on voice migration acceptance.
