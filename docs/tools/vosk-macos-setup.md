# macOS Vosk setup

Use `git lfs pull` for normal checkout preparation. If only the macOS native
library needs repair, use the restore script below.

The script requires Bash, curl, unzip, and shasum.

```bash
bash scripts/download-vosk-macos.sh
```

The [script](../../scripts/download-vosk-macos.sh) downloads the pinned official
wheel, verifies its SHA-256, extracts the native library, verifies that file's
SHA-256, and replaces the repository's macOS library. It accepts no flags and
always restores that pinned asset, regardless of `VOSK_LIB_DIR`. It does not
install Python packages or download the shared model. A failed download or
checksum check leaves the existing asset untouched. Temporary downloads are
removed on exit.

For a custom `VOSK_LIB_DIR`, materialize `libvosk.dylib` there or unset the override.
Build and runtime path handling belong to
[Vosk Library Configuration](../../crates/kiki-speech/architecture.md#vosk-library-configuration).
