# Desktop PTT and Rio audio

## Conversation control boundary

Integration uses its selected [Voice v4 session](rio-voice-v4.md#voice-stream)
for both live input and eligible radio fallback. The [wire examples](../../contracts/fixtures/rio-voice-v4.json)
show the control messages and binary media. For startup and restart, see
[managed readiness](../arch/rio-boundary.md#deployment-and-resource-matrix).

1. At press, capture pre-roll and bind the transmit slot, radio and recipient
   to the press. The selected operation and connection generation bound the
   lifetime of the captured speech.
2. Direct TX4 input requests admission with `utterance_start`. After the grant,
   send the buffered prefix once and continue live at the next offset. Release
   ends the utterance with its sample count. Never resubmit streamed speech as
   radio fallback.
3. Radio input runs local Vosk recognition. A recognized command dispatches
   locally. A low-confidence result or no match can produce a fallback request.
   Only a matching session and final `Fallback` result allow the runtime to
   offer its captured PCM once, with the original `ptt_channel`, `radio_index`
   and `recipient_class`. A recognizer error retains local error feedback.
4. Rio captures the synchronized cockpit baseline at nonempty release. Queued
   turns retain their captured instructions. The [interaction model](../specs/interaction-model.md#compact-cockpit-baseline)
   defines baseline content and source qualification. Cancelling speech does
   not undo an executed Core command.

## Failure modes

Discard stale, withdrawn, timed-out or busy handoffs. An unavailable operation
cannot acquire a later press's audio or replay an earlier one. Status refresh
and PTT never dial a separate audio socket. Without a selected voice route,
the runtime keeps local capture, recognition and feedback. Headless runs only
this local path.

## Core playback

The [Core-owned playback connection](core-rio.md#terminal-playback-checkpoint)
(default port 7202) carries identified output and playback notifications.
Its checkpoints are independent of Voice v4 microphone admission.

## Windows playback checkpoint qualification

The legacy PCM mixer can estimate a conservative played prefix for a terminal,
not exact playback completion. The [terminal playback checkpoint contract](core-rio.md#terminal-playback-checkpoint)
owns its applicability and wire semantics. The mixer tracks real source audio
through resampling and places sparse owner-tagged markers behind the corresponding
samples. It excludes padding, underrun and other lanes from source credit. At the
end of the batch containing a marker, its eligibility deadline is the full batch
duration plus one additional duration of that same batch. Only a later healthy
callback can publish it. This fixed margin is not fitted to a profile; callback
progress alone cannot prove what reached a listener.

Shipped builds currently have no qualified Windows endpoint profiles. A missing
or unmatched profile therefore yields unknown playback. Observed Rio lane mute,
stream error, callback stall, or route or configuration change also invalidates
the estimate. Rio uses fresh-conversation recovery when playback is unknown.
The macOS device timing path does not enable these markers.

Qualify only the exact candidate and endpoint configuration that will use the
estimate. Keep the estimate disabled if a probe is unavailable, inconclusive,
or fails. Repeat qualification after a timing or configuration change; one
passing setup does not qualify other devices or profiles. Use a diagnostic
candidate without changing the operator's routing or PTT configuration:

1. Record the candidate identity, Kiki's actual WASAPI render endpoint, the
   downstream recording point and the complete input/output route. Record sample
   rate, channel count, callback frame size or observed range, maximum healthy
   callback gap, and the marking-batch duration and equal additional margin.
   Capture identifiable speech, including a suitable synthetic stimulus, at a
   matched Windows loopback or equivalent tap representing the qualified output
   point. Verify that the candidate's audio reaches it. Record alignment method
   and uncertainty, and bound any downstream gap where the route includes one
   before judging lead or lag. A particular headset or in-person listener is not
   required.
2. Interrupt identifiable speech during playback and just after mixer drain.
   Compare each frozen source checkpoint to the recording, accounting for that
   bound and alignment uncertainty. Record worst observed lead and lag and the
   repeated fragment. Both windows require zero observed lead and at most one
   short repeated word; otherwise leave the estimate disabled.
3. On the same setup, observe a real partial interruption, the exact matching
   provider truncation acknowledgement and exactly one submission of the
   interrupting utterance in the same conversation. Force a stall or route loss
   and verify unknown playback and fresh-session recovery. Keep acceptance open
   if any observation fails or cannot be made.

A BlackShark preflight observed the Voicemeeter main strip routed to A1 and the
BlackShark output at 48 kHz; a read-only A1 monitor initialized at 48 kHz stereo.
Direct shared WASAPI render loopback on that endpoint returned device-in-use.
The preflight did not observe candidate signal, audible downstream delay, or
interruption timing and continuation. It is not qualification evidence. A fresh
matched-route capture and the observations above are still needed.
