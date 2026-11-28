# Kiki Rio

This standalone v3 service runs a keyless General Conversation exchange using a
deterministic test provider. It listens on a loopback IP, accepts one active client,
and returns fixed PCM for a completed input. TypeScript v2 in `../rio/` is still the
default service.

## Build and run

From a clean checkout, change directory to `kiki-rio/` and use the Go version in
[go.mod](go.mod). The commands work on Windows and macOS independently of the apps.

```sh
go build ./cmd/kiki-rio
go run ./cmd/kiki-rio -listen 127.0.0.1:0 -provider deterministic
```

The process prints its bound address. Use a specific loopback port if a client
needs a fixed endpoint. A second compatible invocation prints the address of
the running service. Ctrl+C closes a foreground service.

The built binary is `kiki-rio.exe` on Windows and `kiki-rio` on macOS.

Use `kiki-rio start` to start or reuse Rio and return without keeping a launcher
open. Use `kiki-rio status` to inspect the ready instance and its current
standalone roster. Use `kiki-rio stop` to see the roster and confirm shutdown.
On Windows, use `kiki-rio.exe` for these commands. Rio stays open after the
last voice client disconnects. The commands share one service namespace per
OS account. An explicit listen address that conflicts with an incumbent returns
an error. macOS managed builds use the installed Apple SDK through cgo.

The [local lifecycle guide](../docs/ipc/rio-local-lifecycle.md) covers the
standalone boundary and the limits of its client evidence.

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
also checks server messages and the declared scenario data. Real provider history
correction, device capture, cockpit fallback and Rust client scenario execution belong
to later stages. See the [v3 protocol](../docs/ipc/rio-voice-v3.md) and
[wire profile](../contracts/rio-voice-v3.json).

CI checks formatting with `gofmt -l .` (empty output), builds and tests the module on
Windows and macOS, and runs `go test -race ./...` on macOS.
