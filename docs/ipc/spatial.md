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
and a random connection identifier on standard input. The connecting worker
echoes the identifier before receiving frames. One fixed frame yields one
fixed response, with no pipelining. The response echoes the epoch, sequence and
capture time. Reject invalid sizes, mismatches, expired results and nonfinite
coordinates. Entries represent current observations only. Focus distance is
the normalized distance to the center of the viewing direction. Support counts
stereo correspondences. Unused bytes are zero. A disconnect clears current
observations. New workers start a new object identity namespace.

## Conversation

Only a device offering the read-only focus tool may return a bounded semantic
observation through [Rio device capabilities](rio-voice-v3.md#device-capabilities).
Keep pixels local. A question pins the target identity, never a future substitute.
A missing target may be described as last seen. Never project historical data.
