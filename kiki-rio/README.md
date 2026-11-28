# Kiki Rio

This standalone v3 service runs a keyless General Conversation exchange using a
deterministic test provider. It listens on a loopback IP, accepts one active client,
and returns fixed PCM for a completed input. The standalone executable can also
select OpenAI explicitly for ordinary General turns. TypeScript v2 in `../rio/`
is still the default service.

## Build and run

From a clean checkout, change directory to `kiki-rio/` and use the Go version in
[go.mod](go.mod). The commands work on Windows and macOS independently of the apps.

```sh
go build ./cmd/kiki-rio
go run ./cmd/kiki-rio -listen 127.0.0.1:0 -provider deterministic
```

The process prints its bound address. Use a specific loopback port if a client needs a
fixed endpoint. Ctrl+C closes the service.

The built binary is `kiki-rio.exe` on Windows and `kiki-rio` on macOS.

### OpenAI personal route

Select `-provider openai` and set `RIO_CODEX_AUTH_PATH` to an explicit absolute
private source as described by the [Rio personal-route recipe](../rio/README.md#personal-route-credential-recipe).
The executable reads the selected source only when it admits a new Start. Wait
for Start to report readiness before submitting audio. Reconnecting to the same
operation does not repeat setup. End closes the provider session.

Local tests use synthetic HTTPS and WebSocket peers to verify setup, input and
reply PCM, and final pilot and Rio transcripts without credentials. They also
verify interruption, exact history truncation and deletion, and continuation
on the same usable operation when a correction stays unconfirmed. Live OpenAI
qualification is pending.

## Verify the first conversation

```sh
go test -v ./internal/voice -run TestGeneralRoundTrip
go test ./...
go vet ./...
go mod tidy -diff
```

The round-trip test starts the service listener on an ephemeral TCP port and uses its
own test client. It requires neither an API key nor audio hardware. The client submits
distinct PCM frames, checks the deterministic reply samples and final count, and
reports device drain.

It checks that playback becomes inactive in the still-open operation before End. It
starts a second operation on the same connection, then shuts down the server
independently.

Go tests read the [shared wire cases](../contracts/fixtures/rio-voice-v3.json)
directly. The Go decoder checks the client direction. The repository contract validator
also checks server messages and the declared scenario data. Device capture,
cockpit fallback and Rust client scenario execution belong to later stages.
See the [v3 protocol](../docs/ipc/rio-voice-v3.md) and
[wire profile](../contracts/rio-voice-v3.json).

CI checks formatting with `gofmt -l .` (empty output), builds and tests the module on
Windows and macOS, and runs `go test -race ./...` on macOS.

### Windows race detector

Run this check on native Windows x64 when changing Windows-specific file or
permission handling, or concurrent session cleanup. Use an up-to-date
[MSYS2 UCRT64 shell](https://www.msys2.org/) to install the GCC package.

```sh
pacman -S mingw-w64-ucrt-x86_64-gcc
```

From PowerShell in `kiki-rio/`, point `CC` at the installed UCRT64 compiler.
Adjust the path if MSYS2 is installed outside `C:\msys64`. GCC must return the
full path to an existing `libsynchronization.a` file.

```powershell
$env:CGO_ENABLED = '1'
$env:CC = 'C:\msys64\ucrt64\bin\gcc.exe'
$env:Path = "$(Split-Path $env:CC);$env:Path"
$syncLibrary = & $env:CC --print-file-name libsynchronization.a
if (-not [IO.Path]::IsPathFullyQualified($syncLibrary) -or
    -not (Test-Path -LiteralPath $syncLibrary -PathType Leaf)) {
    throw 'UCRT64 GCC did not resolve libsynchronization.a.'
}
go test -race -count=1 ./...
```
