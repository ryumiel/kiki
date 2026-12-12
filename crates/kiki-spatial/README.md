# Kiki Spatial

The Windows Integration binary owns an optional worker and local observation
state. [Spatial IPC](../../docs/ipc/spatial.md) defines the boundaries. The
[worker guide](../../kiki-vision-service/README.md) covers model setup.

The following setup requires the implementations in #1205–#1210.

## Opt in

Start from a trusted PowerShell session. Replace these paths with absolute
paths to the prepared interpreter and local model. Start Integration first,
then launch the supported XR app from the same environment. Do not set the
session variable globally. Exit both processes and use a new key to restart.

~~~powershell
$env:KIKI_SPATIAL_SESSION = [guid]::NewGuid().ToString('N')
$env:KIKI_SPATIAL_PYTHON = 'C:\vision\Scripts\python.exe'
$env:KIKI_SPATIAL_WORKER = (Resolve-Path kiki-vision-service/worker.py).Path
$env:KIKI_SPATIAL_MODEL = 'C:\vision\object_detection_yolox_2022nov.onnx'
cargo run -p kiki-desktop --bin kiki-integration
~~~

Use the existing [desktop launch prerequisites](../../docs/getting-started.md).
KIKI_SPATIAL_PROVIDER optionally selects a provider. With no session variable
the ordinary HUD and conversation paths continue without spatial capture.
For diagnostics use `cargo run -p kiki-spatial --example probe` in place
of Integration. Enter current, pin, or read on separate lines. An empty line
ends the probe. Only use trusted interpreter, script and model paths.

## Supported input

The existing application filter remains in force. Version 1 accepts a single
D3D11 session, one stereo projection, left then right swapchain creation,
separate full-size 1280×768 RGBA sRGB textures, one sample, transfer source
usage and one acquisition per eye. The submitted space and time must match
tracked views. Only enable this for stable projection coordinates.
Capture is best-effort at approximately 10 Hz. A spatial marker uses a
separate swapchain and yields to the existing HUD layer limit.

The focus heuristic uses the center of the rectified left image. It does not
measure eye gaze. The first accepted press for a direct speech lease pins
one unambiguous observation. Results expire on space or worker replacement.
An observation that leaves view may be recalled for up to 30 seconds.
The tool only exposes the label, ID, class, local position and age.

Run `cargo test -p kiki-spatial` for wire and selection checks. The
[overlay overview](../../docs/arch/vr-system.md) covers HUD ownership.
