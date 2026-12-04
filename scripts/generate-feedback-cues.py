"""Regenerate Kiki's original feedback cues with Python 3 and FFmpeg/libopus."""

import math
import struct
import subprocess
from pathlib import Path

RATE = 48_000
DESTINATION = Path(__file__).resolve().parents[1] / "sound_effect_source"

# Each note specifies its starting pitch, ending pitch (Hz), and duration (ms).
CUES = {
    "ptt_pushed": [(620, 900, 44)],
    "ptt_released": [(760, 430, 72)],
    "confirmed": [(525, 525, 75), (680, 680, 80), (850, 850, 125)],
    "error": [(450, 360, 105), (340, 230, 145)],
    "earcon_confirmed": [(650, 1050, 72)],
    "earcon_blocked": [(480, 255, 78)],
    "earcon_warning": [(810, 820, 28), (810, 820, 32)],
}


def render(notes):
    pcm = bytearray()
    for index, (start, end, milliseconds) in enumerate(notes):
        if index:
            pcm.extend(bytes(2 * RATE * 12 // 1000))
        frames = RATE * milliseconds // 1000
        for frame in range(frames):
            t = frame / RATE
            progress = frame / frames
            phase = math.tau * t * (start + (end - start) * progress / 2)
            attack = min(1.0, frame / (RATE * 0.005))
            release = min(1.0, (frames - 1 - frame) / (RATE * 0.014))
            envelope = attack * release * math.exp(-0.8 * progress)
            tone = math.sin(phase) + 0.12 * math.sin(2 * phase)
            pcm.extend(struct.pack("<h", round(8300 * envelope * tone)))
    return pcm


if __name__ == "__main__":
    for name, notes in CUES.items():
        encoded = subprocess.run(
            ["ffmpeg", "-v", "error", "-f", "s16le", "-ar", str(RATE), "-ac", "1",
             "-i", "pipe:0", "-c:a", "libopus", "-b:a", "64k", "-fflags", "+bitexact",
             "-f", "ogg", "pipe:1"],
            input=render(notes), stdout=subprocess.PIPE, check=True,
        )
        (DESTINATION / (name + ".opus")).write_bytes(encoded.stdout)
