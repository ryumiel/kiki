# Remote client transport

## Scope and authority

The Mac Rust/Tauri client can attach to Rio over a TCP byte stream carrying the
unchanged native-client v2 NDJSON protocol. This guide owns network setup and
access. The [message schema](../../contracts/native-client.schema.json) owns
messages; the [shared profile](../../contracts/native-client-v2.json) owns version,
audio and wire limits. Its transport/path fields apply only to Unix. The
[remote binding metadata](../../contracts/remote-client-v2.json) references that
profile and owns TCP defaults and trust declarations. The
[shared lifecycle guide](native-client.md) owns ordering, admission, accounting,
deadlines and bounded delivery. The [remote spec](../specs/remote-client-voice-session.md)
owns behavior and remaining physical qualification.

## Access and configuration

TCP is plaintext with no peer authentication or encryption. A configured
address identifies a destination, not an authenticated Host. Matching version
and mode prove compatibility only. Unix filesystem ownership, permissions and
ACL checks do not apply to TCP. Use trusted loopback, or explicitly opt into a
specific address on an operator-managed trusted LAN. No public-network
hardening, discovery, pairing, account, certificate or managed VPN service is
provided. Users manage any VPN/Tailscale access themselves; it is unqualified.

The complete selector rules live in Rio's
[endpoint selector](../../rio/src/transport/remote-endpoint.ts) and
[composition selector](../../rio/src/transport/native-source.ts); the client's
[endpoint parser](../../crates/kiki-desktop/src/client_endpoint.rs) owns destination
syntax. This setup uses the following subset:

- Rio accepts `RIO_CLIENT_TRANSPORT=unix|tcp`; absence preserves Unix.
  Explicit transport settings require `RIO_CLOUD_SOURCE=native_client`.
- TCP defaults to `RIO_REMOTE_LISTEN=127.0.0.1:7202`. Use numeric IPv4 or bracketed
  IPv6 with a nonzero port. A specific nonloopback bind additionally requires
  `RIO_REMOTE_ALLOW_LAN=1`; this opt-in does not authenticate LAN peers.
- Rio rejects empty/unknown transport, DNS names, malformed/zero ports, wildcard
  binds (even with opt-in), remote settings with Unix, and invalid opt-in values.
  These checks precede provider or endpoint allocation. Occupied binds fail.
- Omit `KIKI_RIO_CLIENT_ENDPOINT` to preserve Unix, or set a numeric destination
  such as `tcp://127.0.0.1:7202` or `tcp://[::1]:7202`. Empty values, DNS,
  credentials, paths, queries and fragments are invalid. Failed TCP never falls
  back to Unix. Connection attempts are bounded by the client endpoint owner.

Select exactly one listener per Rio process. TCP does not also expose or modify
the Unix socket. Both transports feed the same gateway/session and admit one
owning client; a competing client receives busy without displacing that owner.
Rio selects DCS, General or Training at startup. Client controls cannot change it.

## iOS platform and audio configuration

The existing Tauri client targets iOS 26.0 or later, built with Xcode 26.6
and its selected iPhoneOS/iPhoneSimulator SDK. Missing SDK/compiler inputs
are build errors. Its mobile entry allocates no desktop runtime services.
Connect/Recover accepts a numeric TCP endpoint, saves configuration and creates
a fresh idle attachment; it never issues Start. Invalid endpoints leave the
current attachment untouched. Capture begins only after acknowledged PTT.
Native input conversion retains history through release; playback advances only
for contiguous AVAudioPlayerNode `dataPlayedBack` completions. Native lifecycle
observers silence media before requesting urgent worker retirement. Foreground
return and permission restoration do not restore old authority.

The initial physical configuration is the built-in iPhone microphone and speaker
with a Mac Rio Host on the same trusted LAN. Available build environment:
Apple Silicon macOS 26.6.2 and Xcode 26.6. The paired iPhone18,3 reports iOS
26.6.1 (23G83) but is currently unavailable; microphone, speaker, signing and
physical LAN behavior remain unqualified. Simulator compilation is separate
from physical qualification.

## Run on one Mac

Use Apple Silicon macOS, the existing [setup prerequisites](../getting-started.md#prerequisites)
and [macOS preparation](../getting-started.md#offline-macos-preparation).
Install repository, Rio and desktop dependencies as described there. Keep provider
credentials in Rio's existing [OpenAI setup](../../rio/README.md#personal-route-credential-recipe).
General needs no Core. From the repository root, start the Host in one terminal:

```bash
RIO_CLOUD_SOURCE=native_client RIO_PROVIDER=openai RIO_CONVERSATION_MODE=general \
RIO_CLIENT_TRANSPORT=tcp RIO_REMOTE_LISTEN=127.0.0.1:7202 npm --prefix rio run dev
```

In Kiki Settings select `rio_client`, then restart as required by
[desktop composition](../../desktop/README.md#rio-client-mode). Launch the client
from a second terminal so it inherits the destination:

```bash
KIKI_RIO_CLIENT_ENDPOINT=tcp://127.0.0.1:7202 npm exec --prefix desktop -- tauri dev
```

Select real microphone/output devices and grant microphone access. Confirm Rio's
General mode and device readiness, explicitly Start, hold PTT while speaking,
release, hear the response, then End. Readiness alone never captures audio.
For Training, stop the owned Host, follow the existing
[MLX role voice setup](../../rio/README.md#mlx-role-voice-setup), then use the same
Host command with `RIO_CONVERSATION_MODE=training`. Explicitly Start and say
“Begin” through PTT; complete the [Fallon drill](../specs/radio-training-fallon-departure.md).
Do not run two Hosts on the same port. Client End/quit leaves the Host alive.

For later LAN testing, bind Rio to the Mac's actual numeric LAN address with
`RIO_REMOTE_ALLOW_LAN=1`, and point the client to that same address and port.
For example, if the Mac owns `192.168.1.20`, use
`RIO_REMOTE_LISTEN=192.168.1.20:7202` and
`KIKI_RIO_CLIENT_ENDPOINT=tcp://192.168.1.20:7202`. Arrange OS network access on
the trusted network. This is configuration guidance, not completed LAN proof.

Loss ends authority and abandons the active drill. Reconnect performs fresh hello
and shows an idle attachment; PTT remains disabled until explicit Start. Start a
fresh drill, with no resumed progress or replayed speech. Changing destination
creates a new attachment; no cryptographic changed-Host detection is available.

## Exchange examples and rejection evidence

These are compact examples against the shared schema, not a second wire definition.
Each line is an LF-terminated JSON object. A normal loopback TCP client begins:

```json
{"type":"hello","request_id":1,"version":2}
```

Rio's dedicated response binds its selected mode before device admission:

```json
{"type":"hello_reply","request_id":1,"version":2,"result":"ok","mode":"general","reason":"version_accepted"}
```

Only after the real device owner establishes readiness does the client send and
await the successful acknowledgement of:

```json
{"type":"media_ready","request_id":2,"ready":true}
```

An explicit user Start sends:

```json
{"type":"start","request_id":3}
```

The successful reply supplies the operation ID. Use that returned ID for
[PTT press, contiguous input, exact release and measured playback](native-client.md#payload-examples-and-sequence).
PTT press must succeed before audio; playback completion requires actual device
drain. Finally, for an illustrative returned operation ID:

```json
{"type":"end","request_id":6,"operation_id":"0123456789abcdef0123456789abcdef"}
```

The [shared fixtures](../../contracts/fixtures/native-client.json) and codecs
validate these message families. The Rust TCP worker test
`tcp_worker_orders_hello_start_capture_release_playback_and_end` in
[client_transport.rs](../../crates/kiki-desktop/src/client_transport.rs) exercises
the ordered positive family; the [actual-peer runner](../../rio/tests/sim/native-client.ts)
exercises production Rust/Rio General, Training and DCS over TCP with fixture media.

Each rejected family below changes one named dimension of an otherwise valid
configuration or exchange. State-dependent failures use the shared lifecycle;
schema-valid does not imply admitted.

| Changed dimension | Rejected example or condition | Source-owned evidence |
| --- | --- | --- |
| Version | Hello `version: 1` instead of `2` | [TCP/Unix gateway tests](../../rio/src/transport/native-gateway.test.ts), Rust `tcp_incompatible_version_never_prepares_media_and_explains_update` |
| Destination syntax | Empty endpoint, or numeric destination replaced by `localhost` | [Client endpoint tests](../../crates/kiki-desktop/src/client_endpoint.rs) |
| Bind opt-in | Specific LAN address without `RIO_REMOTE_ALLOW_LAN=1` | [Remote endpoint tests](../../rio/src/transport/remote-endpoint.test.ts) |
| Bind address | Replace numeric loopback with `0.0.0.0:7202`, even with opt-in | Remote endpoint tests, including production startup rejection |
| Selector | Replace `tcp` with `udp`, or add remote settings to Unix | Remote endpoint tests |
| Operation identity | Replace current operation ID with a retired ID | TCP/Unix gateway tests and actual-peer runner stale-input/recovery cases |
| Input continuity | Change only the next `start_sample` to a discontinuous position | TCP/Unix gateway tests and [session tests](../../rio/src/conversation/native-session.test.ts) |
| Wire shape/size | Add an unknown field; separately exceed the line cap | [Codec tests](../../rio/src/transport/native-client.test.ts) and TCP/Unix gateway tests |
| Peer progress | Stop peer traffic while attachment remains open | TCP/Unix gateway timeout cases and Rust transport tests |
| Queue capacity | Saturate the bounded writer/consumer | [Writer tests](../../rio/src/transport/native-writer.test.ts), TCP/Unix gateway tests, actual-peer pressure/End cases |

Finite line, media and queue bounds prevent unbounded retention; reserved control
capacity preserves End, and deadlines revoke stalled ownership. The
[shared bounds owner](native-client.md#framing-and-bounded-delivery) supplies exact
budgets and cleanup semantics; TCP introduces no new media limits.

## Verification and qualification

On Apple Silicon macOS, after repository setup and Git LFS assets are available:

```bash
npm --prefix rio run test:offline-remote
npm --prefix rio run test:offline-native
npm run validate:docs
```

The [package scripts](../../rio/package.json) invoke the same actual-peer runner;
`test:offline-remote` adds `--tcp`, while `test:offline-native` retains Unix.
The [offline runbook](../../rio/README.md#offline-native-client-qualification)
owns prerequisites, build preparation and evidence details. Deterministic fixture
conformance is completed for TCP and retained Unix: gateway, session, worker,
mode/readiness, Start/PTT/End, playback accounting, competition, malformed/oversized
input, stale identities, bounded loss/pressure and fresh recovery. Fixture media
does not establish physical audio.

### Mac loopback qualification, 2026-10-24

A production Rio Host and actual debug Tauri app used TCP `127.0.0.1:7202` on an
Apple Silicon MacBook Air with its physical Microphone and Speakers. Synthesized
pilot speech was played acoustically during actual PTT and captured by the real
microphone. This was automated acoustic stimulus, not a human pilot, injected
PCM or a subjective listening certification.

General completed explicit Start, microphone input, response and End; independent
microphone recapture confirmed physical response playback. Training completed
the Fallon initial tower call, takeoff clearance, correct readback and drill
completion through the same real-device production TCP path. During another active
drill the client was force-disconnected while Rio stayed alive. Relaunch showed
Training with an empty transcript, idle readiness and disabled PTT until Start;
explicit Start then produced a fresh initial briefing. End returned idle.
This evidence is separate from the older Unix journey and deterministic fixtures.
It does not qualify acoustic latency, echo handling or sustained use.

### Pending physical iOS and LAN gate

The iOS implementation and final milestone qualification remain pending. A physical
Mac Host and iOS device must complete General and the same Host-owned Fallon
drill over LAN, then demonstrate network loss abandoning the drill and explicit
Start creating a fresh drill. Simulator and loopback results cannot replace it.

The future client must declare microphone purpose and handle permission denial
using Apple's [record-permission API](https://developer.apple.com/documentation/avfaudio/avaudioapplication/requestrecordpermission(completionhandler:)).
Qualify LAN permission denial/revocation on real hardware: Apple's
[local network privacy guidance](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy)
explains that initial background access cannot prompt and simulator behavior does
not qualify physical privacy handling. Denial must leave capture and Start unavailable
with actionable recovery; permission restoration alone cannot start an operation.

Qualify [audio route changes](https://developer.apple.com/documentation/avfaudio/responding-to-audio-route-changes),
[audio interruptions](https://developer.apple.com/documentation/avfaudio/handling-audio-interruptions),
and [foreground resignation](https://developer.apple.com/documentation/uikit/uiscenedelegate/scenewillresignactive(_:)),
including background and lock. Kiki's foreground-only policy requires stopping
media and attempting graceful End while runnable; Host deadlines cover undelivered
cleanup. Returning foreground, restoring a route or permission, and reconnecting
must remain idle until explicit recovery and Start. This recovery policy is
Kiki's requirement; Apple documentation supplies platform integration constraints.
None of these physical iOS/LAN/permission/route/OS-interruption/lock scenarios is
claimed complete by the Mac loopback record.
