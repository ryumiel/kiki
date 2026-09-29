# Rio

Rio owns Kiki conversation policy and maps provider tool proposals to Core-owned execution.
See [architecture.md](architecture.md) for lifecycle ownership and the provider boundary.

## Provider selection

`RIO_PROVIDER=grok` is the default. Existing `XAI_API_KEY`, settings-file voice/model preferences
and Grok reconnect/fatal-error handling remain supported. The adapter retains WebSocket PCM
media; failures never switch provider, credentials or billing route.

```bash
cd rio
npm ci
npm run dev
```

`RIO_PROVIDER=deterministic` selects the offline adapter without reading provider credential
files. For deterministic text/tool input and a device-free deployment, use the simulation CLI
below. The native-media variant is an internal provider test double, not a native-client
or live OpenAI integration.

Core endpoints default to command WS `7200` and state HTTP/SSE `7201`, configurable with
`CORE_WS_URL` and `CORE_HTTP_URL`. Normal service composition exposes PCM input on `8080`;
the simulation CLI exposes no media endpoint.

## Supported conversation tools

`execute_comm` is shared by every adapter. Its enum is selected from canonical generated
intent identifiers and its arguments are validated before Core dispatch:

- `COMMS.TANKER_REQUEST_REFUEL`
- `COMMS.AWACS_DECLARE`
- `COMMS.AWACS_PICTURE`
- `COMMS.BALL_CALL`
- `COMMS.MARSHAL_CHECKIN`
- `COMMS.GROUND_POWER_ON`
- `COMMS.ATC_INBOUND`

`execute_checklist` is also shared by every adapter. It exposes only canonical checklist IDs
and one explicit pilot action: `start`, `advance`, or `abort`. Rio rejects malformed proposals
before dispatch and reports only the correlated Core result; unclear checklist identity or action
must be clarified rather than progressed automatically. Core remains responsible for radio units,
recipient availability/category, input eligibility, flight-phase rules, and all checklist state
and evidence decisions. Unsupported names, incomplete arguments and unknown intents are rejected
before dispatch. Full COMMS/Jester coverage is not implemented. The previous hard-coded catalog
also contained noncanonical intent IDs; these are no longer advertised. This deliberately narrows
the advertised surface while preserving Grok connection configuration and media behavior.

## Offline macOS two-process simulation

From the repository root, build with existing dependencies and no native audio/gamepad/Vosk
features:

```bash
npm --prefix rio ci
cargo build -p kiki-headless --no-default-features
```

Terminal 1, from the repository root:

```bash
KIKI_IPC_TOKEN=kiki-local-simulation-test-token \
  cargo run -p kiki-headless --no-default-features -- --simulate ready
```

Terminal 2, from the repository root:

```bash
KIKI_IPC_TOKEN=kiki-local-simulation-test-token \
  npm --prefix rio run simulation
```

The token above is a public fixture for local testing, not a deployment secret. Both endpoints
bind loopback; the CLI only accepts `127.0.0.1`. No OpenAI/xAI credentials, microphone, DCS,
Vosk, HOTAS, VR headset or native desktop client installation is needed. The simulated mission,
startup log and execution results explicitly identify `SIMULATION`. The simulation starts no
DCS transports, device services or provider supervisor and cannot fall through to live actuation.

After Rio prints `"event":"ready"`, enter one JSON object per line:

```json
{"op":"tool","proposal":{"callId":"demo-1","name":"execute_comm","arguments":{"intent":"COMMS.TANKER_REQUEST_REFUEL","recipient":"Texaco"}}}
{"op":"reconnect"}
{"op":"replace"}
{"op":"shutdown"}
```

`text` accepts a JSON-encoded complete proposal in its `text` field; it is deterministic input,
not natural-language recognition. `interrupt` requests speech interruption. Core stops with
Ctrl+C. A duplicate `callId` in the same session produces a suppressed (`null`) result.
An executed result includes a Core trace ID and confirmation from the in-memory executor.

Core scenarios are `ready`, `unavailable`, `stale`, `rejected` and `execution-timeout`.
The latter injects an execution endpoint that never acknowledges its 50 ms deadline; it applies
no action and returns `NOT_IMPLEMENTED` with an explicit simulation explanation using the
existing response contract. Stale state uses Core source age and recipient gating; rejection
uses an untuned radio. The fixture only supplies Texaco on 265 MHz, so other tools require
suitable Core state and can correctly reject in this fixture.

Use `CORE_WS_PORT`/`CORE_HTTP_PORT` on Core and matching URLs on Rio for distinct endpoints.
The automated suite allocates separate ephemeral loopback endpoints and a control fault proxy:

```bash
cargo build -p kiki-headless --no-default-features
npm --prefix rio run test:simulation
npm --prefix rio test
cargo test -p kiki-runtime --no-default-features simulation
```

From the repository root, `npm run validate:macos-preparation` runs the aggregate preparation
checks, including documentation, formatting/lint, Rust without native features, the two-process
harness, desktop/Rio tests, and contract/codegen validation. Install root and desktop npm
dependencies as well as Rio dependencies before running that aggregate. The existing
`validate:local` remains the default-feature suite and still requires the platform's Vosk
library to link its Rust tests; lack of that library does not prevent the explicit simulation.

The bounded harness verifies authorization, protocol mismatch, a valid action, unavailable
recipient, stale state, rejection, execution deadline, duplicate Core traces/provider events,
late results, uncertain connection loss, reconnect/resync and provider replacement. Child
processes and ports are closed in cleanup. Provider unit tests additionally cover interruption,
old-session events, pending limits and shutdown without a consuming UI.

## Deployment boundary

One explicitly launched Rio CLI owns the conversation in this simulation deployment; do not
also start the desktop or default runtime supervisor. The control path carries no media or
provider credentials. An IPC token authorizes the local peer; a health ACK after handshake
establishes that the server accepted it. Trace IDs correlate results and are not universal
idempotency keys. Simulation retains at most 1,024 trace fingerprints for its process lifetime;
conflicting duplicates reject, and capacity requires an explicit restart. Nothing automatically
replays a command after timeout, reconnect, session replacement or process restart.

For a future cross-host deployment, keep listeners on loopback and use an operator-managed
authenticated, encrypted tunnel (for example SSH with verified host keys) for both control and
state endpoints, with a privately paired IPC token. Plain WebSocket/HTTP is **not** transport
protection on a LAN. This task adds no TLS gateway and qualifies no LAN, firewall or Windows
behavior. See [Core-Rio IPC](../docs/ipc/core-rio.md) for protocol and security ownership.

The accepted next direction is a Rio-owned OpenAI adapter and Kiki's existing
Rust/Tauri desktop in client mode, independent of local Core/runtime startup.
Rust owns devices/audio and client transport; the frontend owns presentation.
Airbridge changes are not a delivery dependency. Provider WebSocket and Rio-owned native WebRTC remain options;
client transport is an independent choice. See [architecture.md](architecture.md) for the
implementation gaps and [native-client behavior](../docs/specs/native-client-voice-session.md)
for acceptance requirements. The current CLI does not expose this future client service.
Credential renewal, real audio/tool round trips, reconnect, Windows hardware and live-provider
qualification remain separate work; direct personal authentication feasibility is accepted.

## Intended local native-client service

This configuration describes new implementation work, not runnable support yet.
Keep the existing Node service and default `RIO_PROVIDER=grok`. Explicitly select
`RIO_PROVIDER=openai` for the new adapter and `RIO_CLOUD_SOURCE=native_client` for
the private local client endpoint; `legacy` remains the cloud-source default.
An invalid selection fails startup rather than silently changing provider/source.
Use the same Kiki data directory in the desktop and Rio. The
[client IPC owner](../docs/ipc/native-client.md) specifies the socket, permissions
and limits. Operator startup of Rio and simulated Core is sufficient; no daemon
installer, automatic supervisor or new port allocation is required.

### Personal-route credential recipe

For v1, explicitly configure an absolute `RIO_CODEX_AUTH_PATH` to the authorized
Codex-managed source. Do not search other stores, expand relative paths or choose
another billing route. Apply the [trusted ancestor-chain rules](../docs/ipc/native-client.md#local-connection-and-trust)
to every directory component of this path: no symlinks, untrusted owners, writable
shared ancestors or ACL-granted replacement rights. Root and malicious same-user
processes remain outside the local-user isolation boundary.

At each explicit Start, open the final entry atomically with no-follow, read-only
and nonblocking semantics. On that same descriptor, require a regular file owned
by the current user, no group/other mode access or ACL access for other non-root
users, and size at most 64 KiB. Read at most 64 KiB plus one byte from that
descriptor and reject overflow even if the file grew after inspection. Do not
validate a pathname and reopen it for reading; close the descriptor on every path.
A directory, device, FIFO, symlink, unsafe ancestor or failed check produces an
explicit recovery error before any mint request. A Codex refresh that atomically
replaces the pathname cannot redirect the already opened descriptor. Compare descriptor metadata before and after the bounded read; malformed JSON
or detected in-place modification fails the attempt; recovery requires a new
explicit Start, never automatic refresh or a different source.

Extract only `tokens.access_token` from the bounded JSON. Parsing the source may
encounter other fields, but Rio must never use, log or persist refresh tokens or
copy the auth store. Codex remains the sign-in/refresh owner; Rio owns this read
and the temporary connection credential. Socket directories, socket entries and
the lifetime service lock retain their separate resource checks in the IPC owner;
the shared ancestor trust rule does not substitute for validating the opened file.

The selected implementation recipe, supported by the pinned
[Voice Relay credential helper](https://github.com/hyungchulc/voice-relay/blob/edb7598d007afdfbdd7c3cc181cf8ea34a003e4f/Helpers/voice-relay-realtime-credential.mjs)
and [native transport](https://github.com/hyungchulc/voice-relay/blob/edb7598d007afdfbdd7c3cc181cf8ea34a003e4f/Sources/NativeRealtimeAudioTransport.swift), is:

1. POST to `https://api.openai.com/v1/realtime/client_secrets` with the source
   access token as a Bearer header and JSON `{session:{type:"realtime",model}}`.
2. Decode the direct `value`/`expires_at` response or nested `client_secret`
   equivalent. The selected recipe treats `expires_at` as Unix epoch seconds,
   consistent with the pinned helper's `Date.now() / 1000` comparison. Require a
   nonempty value and a positive safe integer expiry; do not coerce strings or
   guess units from magnitude. Normalize the wall clock to seconds and require
   `expires_at > now_ms / 1000 + 5`, checked again before connection. Equality
   fails; keep the fractional current second so the full margin remains. The
   five-second margin is Kiki policy; missing/unknown expiry is rejected. This
   response recipe remains subject to the personal-route compatibility smoke.
3. Open `wss://api.openai.com/v1/realtime?model=...` using subprotocols `realtime`
   and `openai-insecure-api-key.<temporary credential>`. Provider model/voice
   remain owned by the existing Rio policy; no model migration is implied.
4. Await configuration acknowledgement before accepting PTT. Release source and
   temporary token references after their required use; redact authorization and
   subprotocol headers from all diagnostics. No provider secret goes to desktop
   or Core. Expiry is admission eligibility, not an invented active-session timer.

Use fixed provider origins, reject redirects, cap mint responses at 64 KiB and
use a five-second mint deadline within the client's Start budget. The source
parse/mint/upgrade/configuration sequence also obeys the overall Start timeout.
On authentication/provider loss, close the operation and show explicit recovery
and fresh Start. Do not silently remint, reconnect an old operation, implement
OAuth refresh or switch provider/route. If interruption history cannot be reliably
reconciled, close the operation and require Start instead of guessing what was heard.

The external source is implementation precedent, not Kiki live qualification.
Use redacted/fake-token fixtures for both response shapes, missing/string/fractional
expiry, expired credentials, exactly five seconds remaining, just over the margin,
fractional wall-clock seconds and expiry during setup before upgrade. Fixtures
must supply epoch-millisecond clocks explicitly and compare normalized seconds,
never compare response seconds directly with `Date.now()`. Require filesystem
tests with a fake auth source: writable/ACL-controlled ancestors, symlink swap
between inspection and open, FIFO/device rejection, file growth, and atomic
replacement after open must never cause unchecked bytes to reach minting.
These adapter/filesystem tests are implementation obligations, not checks provided
by the native-client JSON fixtures. Use
one separately authorized compatibility smoke: prerecorded PCM, configuration
acknowledgement, complete synthetic tool/result continuation, audio, cancel and
close. No two-transport bake-off or speculative WebRTC worker is required. Record
verified behavior and remaining gaps before claiming live support.
