# Vosk macOS binary

`libvosk.dylib` is the unmodified `vosk/libvosk.dyld` entry from the official
[Vosk 0.3.44 macOS universal2 wheel](https://pypi.org/project/vosk/0.3.44/#files).
The upstream binary contains arm64 and x86_64 slices and is retained unchanged
for checksum verification. Kiki uses it for
[Apple Silicon macOS support](../../docs/getting-started.md#macos-native-tests);
the bundled x86_64 slice does not imply Intel Mac support. This platform uses
0.3.44 because the upstream 0.3.45 release does not publish a macOS binary.

[The restore script](../../scripts/download-vosk-macos.sh) pins the download URL
and SHA-256 hashes of both the wheel and extracted library. The binary is stored
in Git LFS. No Python package installation is needed.

The library links to macOS Accelerate, libc++, and libSystem. Its original
install name is `libvosk.dylib`; the build prepares a separate copy as described
in [Vosk library configuration](../../crates/kiki-speech/architecture.md#vosk-library-configuration).

Vosk uses the Apache License 2.0. [COPYING](COPYING) is the upstream license
from the [v0.3.45 source release](https://github.com/alphacep/vosk-api/blob/v0.3.45/COPYING);
the 0.3.44 wheel declares the same license but does not include a license file.
