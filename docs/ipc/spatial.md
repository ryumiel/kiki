# Spatial capture and vision

[Spatial v1](../../contracts/spatial-v1.json) defines byte sizes, Python struct
formats, offsets and expiry. This optional Windows path keeps [HUD v4](vr-overlay-shmem.md)
independent. The XR app and Integration must explicitly opt into the same private
session. Only use it for a trusted app whose projection space remains fixed
relative to the scene. A runtime eye pose alone cannot reveal locomotion in a
virtual world. Disable capture for applications with unknown transforms.

## Local transport

Integration exclusively creates a pagefile mapping with a fresh 32-hex-digit
session suffix. The app opens it in the current Windows session. Both sides
try to change the aligned 32-bit lock from zero to one, release with a store
of zero and skip contention. One publisher replaces the latest pair and sets
ready to one. Integration clears ready after copying. Never hold this lock
during inference, network I/O or GPU waits. An abandoned lock stops delivery.
Use a new session after process loss. The suffix selects a mapping within a
trusted desktop, and does not isolate hostile programs running as the same user.

The producer increments a nonzero epoch on session or space changes and
invalidates queued responses. Sequences increase within each epoch.
OpenXR display time identifies the projection. Age uses Windows uptime in
milliseconds. Eye transforms map eye to projection space in meters with
unit xyzw quaternions, right-handed axes and forward along negative Z.
Intrinsics refer to pixel edges in each downscaled eye. Rows start at the top.

## Worker exchange

Integration starts a trusted Python worker and passes an ephemeral loopback port
and a random connection identifier on standard input. Send the decimal port,
one ASCII space, 32 lowercase hexadecimal ASCII characters and LF. Connect to
127.0.0.1 over TCP and echo exactly the 32 identifier bytes without a newline
before receiving frames. One fixed frame yields one
fixed response, with no pipelining. The response echoes the epoch, sequence and
capture time. Reject invalid sizes, mismatches, expired results and nonfinite
coordinates. Entries represent current observations only. Focus distance is
the normalized distance to the center of the viewing direction. Each object ID must be unique and nonzero within a reply. COCO class indices
range from 0 to 79. Confidence must be in [0.6, 1] and focus distance must be
nonnegative. Support counts image corners in the disparity consensus region
and must be at least five. All six floating-point fields must be finite. Unused bytes are zero. A disconnect clears current
observations. New workers start a new object identity namespace.

## Conversation

Only a device offering the read-only focus tool may return a bounded semantic
observation through [Rio device capabilities](rio-voice-v4.md#device-capabilities).
Keep pixels local. Rio supplies the capturing `operation_id` and numeric
`utterance_id` in the read-only invocation arguments.
The model supplies neither field. Ignore calls without a matching local turn.

For a [one-shot question](../specs/interaction-model.md#one-shot-spatial-questions),
the user selects cup A and turns toward cup B on a different track.
The [marker](../../openxr-layer/src/spatial_marker.inl)
can follow the current center candidate B. Look up A’s pinned ID and class
without substituting B’s ID, even if both cups have the same label.
The [worker](../../kiki-vision-service/spatial.py) estimates identity from
class, position and appearance. Similar nearby cups can be mistaken for the
same object across frames.

| State at lookup | Answer |
| --- | --- |
| `current` | Use A’s latest valid position, including any movement observed since selection. |
| `last_seen` | A lacks a fresh match. Describe its last known position as historical. Never project a marker there from history. |
| `unavailable` | The pin is missing, expired or invalid. Say the position cannot be confirmed. A new worker generation or space epoch invalidates the old identity even if a numeric ID recurs. |

In the [Rust scene policy](../../crates/kiki-spatial/src/lib.rs),
`pin_survives_turn_but_not_reset` checks target identity, the last observed
position and rejection after reset. `Scene::answer` checks both generation and
epoch. The [Go round trip](../../kiki-rio/internal/voice/spatial_test.go)
checks delivery of the tool result to the model. It does not exercise headset
tracking or speech playback.
