# Rio v2 compatibility reference

Go v3 is the default service. Existing iPhone DCS and Fallon Training hosts retain the TypeScript package's `dev`, `dev:pretty`, `build` and `start` commands during migration. Follow the [iPhone host restart instructions](../docs/ipc/remote-client.md#legacy-iphone-tcp-compatibility) for those deployments. Other v2 package recipes below are historical. The root `test:legacy-*` commands run compatibility fixtures. See the [Go service guide](../kiki-rio/README.md) for new installations.

Rio owns Kiki conversation policy and maps provider tool proposals to Core-owned execution.
See [architecture.md](architecture.md) for lifecycle ownership and the provider boundary.

## Voice route selection

Rio selects a voice route at startup. Omitting the selector uses Kiki
Integration voice. See the [deployment matrix](../docs/arch/rio-boundary.md#deployment-and-resource-matrix)
for ownership and supported mode/provider combinations.

To migrate an existing environment, replace `RIO_CLOUD_SOURCE=legacy` with
`RIO_CLOUD_SOURCE=kiki_integration`, or `RIO_CLOUD_SOURCE=native_client` with
`RIO_CLOUD_SOURCE=kiki_frontend`. Keep the existing `RIO_CONVERSATION_MODE` and
`RIO_PROVIDER` settings. The old values still work as input aliases. Apply the
updated environment on your next Rio restart.

## Provider selection

`RIO_PROVIDER=grok` is the default. Existing `XAI_API_KEY`, settings-file voice/model preferences
and Grok reconnect/fatal-error handling remain supported. The adapter retains WebSocket PCM
media; failures never switch provider, credentials or billing route.

xAI sessions select the model in the connection URL. Omitted/blank model and the
previous `grok-2-realtime` default resolve to the pinned `grok-voice-3.0`;
other configured model IDs are sent explicitly. `grok-voice-latest` is an opt-in
alias whose acknowledged version may change upstream.

Provider readiness requires a matching session acknowledgment, including manual
turn mode. Failed setup emits bounded, attempt-correlated diagnostics without
prompt or media content. See [configured-session readiness](../docs/arch/audio-and-ptt.md#xai-configured-session-readiness)
for accepted acknowledgment forms, diagnostic fields and verification limits.

Set `xai.reasoning-effort` to `high` or `none` through Kiki settings. The persisted
JSON field is `xai.reasoning_effort`; old files default to `high`. Restart Rio to
apply model, voice or reasoning changes. `none` disables provider reasoning but
does not guarantee uninterrupted audio delivery.

When manually restarting Rio for a running Integration instance, export
`KIKI_DATA_DIR` in the launch shell with the absolute path to the private data
directory used by that user's Core. This lets Rio find the instance's existing
[Core IPC credentials](../docs/ipc/core-rio.md#token-distribution). If the
connection address or either port differs from the defaults, set `CORE_WS_URL`
to the running Core's command WebSocket URL and `CORE_HTTP_URL` to its state
HTTP URL in the same shell.

```bash
cd rio
npm ci
npm run dev
```

`RIO_PROVIDER=deterministic` selects the offline adapter without reading provider credential
files. For deterministic text/tool input and a device-free deployment, use the simulation CLI
below. The native-media variant is an internal provider test double, not a native-client
or live OpenAI integration.

`RIO_CLOUD_SOURCE=kiki_frontend RIO_PROVIDER=openai` explicitly selects the direct WebSocket adapter. Set an absolute
`RIO_CODEX_AUTH_PATH` to a private source covered by the recipe below. Start
reads the source once for a new native operation.

Core endpoints default to command WS `7200` and state HTTP/SSE `7201`, configurable with
`CORE_WS_URL` and `CORE_HTTP_URL`. Kiki Integration voice exposes PCM input on `8080`;
the simulation CLI exposes no media endpoint.

### Windows Integration with OpenAI

In Windows Integration, **Dashboard → Configure AI provider** opens **Settings → AI provider**.
Grok supports model, voice (default `Sal`) and high or none reasoning. Save or
remove the Grok API key separately in its owning Integration. The OpenAI profile
uses `gpt-realtime-2.1`, `marin` and provider-default reasoning.
Select a provider, review the pending changes and apply. A running Rio restarts
when its effective configuration changes. A stopped Rio stays stopped.
After an interrupted Apply, Settings reads the saved configuration again.
Use **Check again** if that read fails. After an unconfirmed auth-path reset,
**Use saved path** adopts the displayed path without changing Rio. If activation is
uncertain, choose **Restart Rio** or **Start Rio** based on the observed status. Use the voice status beside the Core connection indicator to see when
Rio is ready for PTT. For OpenAI, the **OpenAI auth file path** field defaults to
`%USERPROFILE%\.codex\auth.json`. Enter an absolute path to use a different
file. Clear the field and apply to restore the default. If Rio reports that
the file is unusable, correct the path or its permissions and apply or restart Rio.

Use the same Integration microphone, PTT binding, radio context and playback
device as for Grok. Start Rio under the Windows account that owns the authorized
Codex credential, using its existing Integration launch configuration. For
example, set these values in the PowerShell session launching Rio:

```powershell
$env:RIO_CONVERSATION_MODE = 'dcs'
$env:RIO_CLOUD_SOURCE = 'kiki_integration'
$env:RIO_PROVIDER = 'openai'
$env:RIO_CODEX_AUTH_PATH = 'C:\absolute\private\auth.json'
npm --prefix rio run dev
```

Wait for provider readiness before pressing PTT. OpenAI uses the existing
Integration admission and audio route. For provider changes, restart Rio. To
return to the default, clear `RIO_PROVIDER` or set it to `grok` and restart.
During an interruption with unknown playback, Rio discards the interrupted turn
and starts a fresh OpenAI session. When readiness returns, press PTT again.

For a matched Windows check, record the build, ingress, binding, radio context,
output device and selected provider for both runs. Confirm capture, release,
transcript presence and audible reply. Include the OpenAI partial interruption
and recovery observed on that build. Keep credential contents and captured
speech out of the record.

## TCP client transport

Kiki Frontend voice can select one TCP listener instead of Unix. Both use the same
v2 gateway, session and single-owner lifecycle. See the
[remote client guide](../docs/ipc/remote-client.md) for exact selectors, Mac
invocation, plaintext trust assumptions, valid/rejected exchanges and completed
Mac versus pending iOS/LAN qualification.

## General voice without Core

The [process composition source](src/transport/native-source.ts) owns selectors
and supported combinations. DCS remains the default. For General on the Mac,
select the mode, Frontend voice route and provider explicitly, using the same absolute
Kiki data directory as the desktop client:

```bash
RIO_CONVERSATION_MODE=general RIO_CLOUD_SOURCE=kiki_frontend RIO_PROVIDER=openai \
  KIKI_DATA_DIR=/absolute/private/kiki-data \
  RIO_CODEX_AUTH_PATH=/absolute/private/auth.json npm run dev
```

The credential recipe below still applies. For offline component tests, replace
`openai` with `deterministic`; that fixture does not generate live replies.
General allocates no Core resources and does not read the Core IPC token, even
when Core addresses or credentials are inherited. It advertises no tools and
rejects every proposed action before domain dispatch. Its
[session policy](src/conversation/policy.ts) uses ordinary English conversation.

Mode is fixed until Rio restarts. Attach the desktop client, make local media
ready and explicitly Start; attachment does not enable microphone capture.
After End, a fresh Start creates a new operation. For provider or credential
failure, repair that component and explicitly Start again; do not launch Core
as General recovery. Retired speech is not replayed. General component tests do
not establish desktop presentation or physical microphone/playback qualification;
the [General specification](../docs/specs/general-voice-chat.md) owns those limits.

## Local Fallon Training

Select `RIO_CONVERSATION_MODE=training` with the same explicit native-client,
OpenAI, data-directory and authorized credential-source settings shown above.
Attach the Mac client, Start silently, then use PTT to request the brief. The
[Training spec](../docs/specs/radio-training.md) owns behavior; the checked-in
[Fallon card](../docs/specs/radio-training-fallon-departure.md) supplies prompts.
The card is read locally; no sibling checkout or download is needed.

Live Training and controlled offline tests use the same directed adapter and
scene lifecycle. Offline tests inject explicit transcript, Director, assessment
and audio fixtures; they do not establish model quality or physical usability.
Production startup rejects `RIO_PROVIDER=deterministic` with Training because
that process has no fixture controls. Use `RIO_PROVIDER=openai` for live Training.

The [Training adapter](src/conversation/training-directed.ts) coordinates three
roles:

- [Scenario Director](src/conversation/scenario-director.ts): a persistent
  text model session that controls tower behavior, scenario transitions and
  speaker routing using the finalized shared transcript and current scene.
- [Flight Instructor](src/conversation/flight-instructor.ts): private semantic
  assessment and requested natural coaching. A private text session evaluates
  attempts independently; a separate persistent Realtime session provides Marin
  speech for briefings, help and review. Private work never occupies the public
  voice slot.
- [Role Voice Provider](src/conversation/role-voice.ts): local MLX Audio synthesis
  for the Director's tower dialogue, with a separate stable voice.

[Shared transcription](src/conversation/live-transcription.ts) sends accepted
microphone frames to a dedicated live transcription session during PTT. Partial
text is provisional. Stable, complete-looking partials can start bounded private
Director work and phrase synthesis during capture. Only released, finalized matching input and
a complete validated tower routing header authorize first-phrase playback;
the remaining Director response can arrive while that phrase plays. Revised input discards the
candidate and uses a fresh final request. At most one candidate runs while PTT
is held and a second can use a new transcript update with terminal punctuation
or an existing complete-looking ending during finalization. At release, the
latest complete-looking partial may also replace an existing candidate whose
normalized words differ, even if that correction arrived while PTT was held.
The replacement waits for any in-flight candidate to settle and uses the same
reserved second slot. Unpunctuated readiness and frequency endings can therefore
start private work before the final transcript arrives. This is only an
eligibility hint: the same 50 ms stability wait, bounded request budget and
final-match admission still apply. Release alone does not start a first
candidate or repeat a candidate with matching words.
Requests run serially. A mismatching final transcript cancels obsolete work and
recovers its connection before the final retry; it does not wait for the obsolete
response timeout. Speculation still increases cloud and local inference work.
Speculative responses use isolated
input and never become conversation history. All cloud connections use the explicitly authorized credential source.
End closes sessions and invalidates pending work; Start begins fresh.

The live transcriber defaults to the `low` delay setting. Its Rio-local
`RIO_TRAINING_TRANSCRIPTION_DELAY` option accepts `low` or `minimal` and is captured
when the provider is constructed; unsupported explicit values fail configuration.
See [the implementation](src/conversation/live-transcription.ts) for configuration
and request construction. Both session creation and update use the requested mode.
Timing logs identify the requested mode, not a server-confirmed effective setting;
the service may omit it from the session acknowledgement. `minimal` is an opt-in
latency experiment with a possible transcription-quality tradeoff. Changing the
mode does not change the model, context prompt, manual commit, final-transcript
reconciliation or cancellation gates. Evaluate names, numbers, negation,
corrections, noise and real microphones before deployment; synthetic samples
alone do not establish microphone accuracy.

The Director receives fixed lesson context at startup and current scene, pending
prompt and measured dialogue each turn. Its instructions request only the existing
function call, with role dialogue and handoff context in their designated fields,
to avoid unused assistant preambles. The request places the current transcript
after scene history and advisory evidence so the newest transmission is the last
input presented to the Director; all context values and confirmation labels are
preserved. Its request also identifies the existing
action-to-prompt delivery mapping and complete current-transmission retry unit.
Private scene metadata also states whether Host rules permit briefing delivery,
the stage it preserves, and the radio task following full briefing playback.
Eligibility alone does not select the learner’s intent or override review/help.
These are lifecycle and lesson facts, not an inferred learner intent or assessment;
the Director still chooses the action and wording. Only measured delivery of a
`brief` action satisfies a pending briefing; conversational Instructor delivery
does not. Director instructions distinguish briefing delivery requests from
informational questions and use host pending state rather than recent dialogue
to determine whether the briefing was heard. A pending briefing does not turn a
review request into a delivery request. Repeating a briefing preserves
the host stage and its next radio task. At release, matching speculative work
can be reused while the private Instructor assesses the final transcript.
Without a reusable candidate, final Director generation and assessment run
concurrently. The Director need
not wait for an assessment, tool result or private response retirement before
local tower playback. A delayed, rejected or disagreeing private assessment
cannot undo the scenario response. It belongs only to its frozen attempt;
late results cannot replace a newer assessment. Requested review identifies
pending or unavailable evidence explicitly, independently of established tower
acceptance and measured scenario progress. The latest private attempt retains
its transcript, frozen stage and reference observations across help turns.
Bounded context projection removes duplicate history before evidence; any
remaining omission is explicit and cannot be presented as an assessed result.
General public context updates omit the private attempt record. Briefing handoffs
also omit assessment records, earlier conversation text and playback text; they
provide the current request and measured delivery state. Conversational Instructor
handoffs retain the latest attempt transcript, availability and semantic feedback
for relevant requested review, while excluding raw lexical reference checks.
Those checks remain private advisory input to assessment and scenario direction.
Briefing instructions require both holding-short position and runway and exclude assessment
status commentary. Director and Instructor instructions preserve the starting
position as holding short of the assigned runway, outside it before entry,
without inventing taxiway or holding-point details. Equivalent learner wording
does not require a literal preposition. Speech remains naturally generated
without text filtering.
Earlier requested reviews remain in the persistent session history; this context
boundary does not erase that history.

The [deterministic evaluator](src/conversation/training-drill.ts) supplies private
advisory pattern findings from the shared transcript to both semantic roles.
Both receive the same structured lesson acceptance policy. Recognition remains
probabilistic. Both semantic roles judge current spoken meaning independently
of transcript spacing and lexical matches; substantive omissions, negation and
wrong values still require correction. Pattern matches neither award nor veto
scenario transitions or learning assessments. The Director proposes scene actions; the Host validates
turn authority, stage and measured prompt prerequisites. The Instructor supplies
learning feedback without controlling the tower's response. Ordinary radio
exchanges contain role dialogue, not grading checklists. Director instructions
place the operative clearance or concrete retry immediately after the callsign,
retaining every lesson fact in the complete response. Completion starts with
acceptance. This is intended to reduce spoken lead-in without rewriting generated text,
changing phrase boundaries, or relaxing complete measured playback requirements.

Private assessment requests text only and has no public media callbacks.
Instructor speech is requested only when the Director routes the current turn
to the Instructor. Tower speech always uses MLX. Neither private grading nor
provisional transcript deltas authorize public audio. The fully generated
Director response must preserve the admitted action, speed and dialogue prefix.
Contradiction or failure after early playback ends the drill; it cannot retract
already heard audio. Final generation totals require complete validated output.

Only one speaker plays at a time. Instructor speech uses provider identities;
MLX speech uses Host-local identities and native measured playback. Local role
items are never sent to OpenAI for truncation. Interrupted prompts remain pending;
only complete playback marks a prompt heard or commits drill completion. PTT and End cancel pending Director,
synthesis and playback work, and stale results cannot restore it. Missing or
invalid MLX output fails visibly without substituting an Instructor voice.
Interrupting unfinished Director work waits for connection recovery before
another capture can start. Tower PCM uses a [monotonic sample clock](src/conversation/pcm-pacer.ts)
rather than adding a relative delay after every packet; cancellation fences every send.

### MLX role voice setup

Run the Role Voice Provider on the same Apple Silicon Mac. The lesson remains
checked in; MLX model and English language assets require an initial download.
Use an isolated Python environment. The following package combination supports
the default Kokoro voice:

```bash
uv venv --python 3.11 /tmp/kiki-mlx-env
uv pip install --python /tmp/kiki-mlx-env/bin/python 'mlx-audio[server]==0.5.9' 'misaki[en]==0.9.4'
VIRTUAL_ENV=/tmp/kiki-mlx-env /tmp/kiki-mlx-env/bin/python -m spacy download en_core_web_sm
VIRTUAL_ENV=/tmp/kiki-mlx-env /tmp/kiki-mlx-env/bin/python -m mlx_audio.server --host 127.0.0.1 --port 21003
```

Keep that process running while using Training. Install language assets before
starting the server; a failed automatic language download can leave a synthesis
request unfinished. Warm the model before the first drill to avoid download and
model-load latency:

```bash
curl --fail --max-time 180 http://127.0.0.1:21003/v1/audio/speech \
  -H 'Content-Type: application/json' \
  -d '{"model":"mlx-community/Kokoro-82M-bf16","voice":"am_adam","input":"Navy Fallon Tower.","response_format":"wav"}' \
  -o /tmp/kiki-role-voice-check.wav
```

Before a live latency qualification, require successful synthesis and valid,
non-silent decoded PCM from the configured Role Voice Provider. Cloud startup
readiness alone does not establish local voice availability: the Instructor can
deliver a briefing while the local MLX service is stopped. Keep the service
running for the entire cohort and retain failed attempts in the evidence.

Training failure guidance identifies the Role Voice Provider, Flight Instructor,
Scenario Director or transcription service when the source is known. The first
required-service failure survives cleanup so subsequent cancellation cannot
replace it. Rio diagnostics include the service and stage without raw provider
messages, credentials or learner text. Check local synthesis for a Role Voice
Provider failure; check the named cloud service's configuration and connectivity
for a cloud failure, then explicitly Start again. Private-assessment failures
leave tower responses available and are reported separately as advisory.

| Variable | Default | Meaning |
| --- | --- | --- |
| `RIO_ROLE_VOICE_URL` | `http://127.0.0.1:21003` | Local MLX Audio server base URL; redirects and non-loopback endpoints are rejected. |
| `RIO_ROLE_VOICE_MODEL` | `mlx-community/Kokoro-82M-bf16` | MLX TTS model identifier. |
| `RIO_ROLE_VOICE` | `am_adam` | Stable tower voice, distinct from the Instructor's Marin voice. |

The adapter requests WAV and requires mono 24 kHz signed 16-bit PCM; a different
model must satisfy that format. The
[private phrase queue](src/conversation/role-audio-prefetch.ts) feeds decoded
Director dialogue prefixes to bounded sequential MLX requests. Each WAV phrase
is validated before paced native playback. The first phrase can end at a
comma, semicolon or colon after at least 12 characters, allowing short callsigns
to synthesize before the remaining sentence. Later phrase thresholds and
numeric-punctuation protection remain in force. The adapter removes at most 300 ms
of contiguous initial near-zero padding, retaining 40 ms before the first sample
above amplitude 8 (signed 16-bit PCM). Entirely silent buffers and internal pauses
are unchanged. This is conservative padding removal, not speech detection;
quiet speech and prosody still require listening qualification. Remaining phrases
can synthesize while earlier audio plays. This is incremental phrase synthesis, not a streaming
MLX HTTP response. Sample offsets stay contiguous across phrases; generation
and output totals are published only after the full response finishes. MLX is the
Mac backend, not a Windows deployment solution. Failure to start the local server
or preload assets cannot silently select another speech backend.

The Role Voice Provider keeps an in-memory least-recently-used cache of completed,
validated, trimmed PCM. Keys preserve exact text and speed; endpoint, model and
voice are immutable for each provider instance. The cache holds at most 64 entries
and 8 MiB of accounted PCM/key bytes. It returns independent buffers, never shares
in-flight requests, and does not reuse or insert results for aborted calls. The
cache survives drill restarts on the same provider but is not persisted to disk.
Cache hits still pass the same turn, finalized-transcript and playback admission
checks as newly synthesized audio; the cache never selects dialogue or progression.
Connection setup makes one best-effort private synthesis request for the exact
callsign prefix from the lesson clearance at normal speed. This warms the same
cache without delaying readiness or producing playback. The request has a
two-second timeout and is cancelled when startup is retired. Generated dialogue
must still match the cached text and speed exactly.

For latency diagnosis, enable `LOG_LEVEL=debug`. The `rio:live-transcription`
message `Live transcription turn timing` records one metadata-only summary per
settled turn: append/enqueue/local-send completion, partial arrival, commit enqueue
and acknowledgement, final arrival, settlement, counts, and terminal outcome.
Times are monotonic offsets from turn begin; missing stages are null. Append is
Rio receiving PCM, not microphone hardware capture. WebSocket enqueue and send
callbacks do not measure server receipt. Final arrival and settlement remain
separate when commit acknowledgement arrives later. `rio:training-directed`
records actual Director dispatch relative to release and the latest partial,
including local scheduling delay. `rio:role-voice` reports exact cache hits/misses,
synthesis duration and cache size; miss sizes describe the cache before insertion.
[Candidate diagnostics](src/conversation/training-directed.ts) explain scheduling
eligibility and compare provisional candidates with the final transcript using
metadata only. Eligibility does not imply a candidate will match the final words;
these diagnostics do not change scheduling, admission or cancellation rules.
[Provider request timing](src/conversation/openai.ts) and
[Director scene timing](src/conversation/scenario-director.ts) distinguish the
server response event, first argument delta, usable routing header and
first nonempty dialogue text. This separates response startup from incremental header
assembly; server events do not establish server compute time or network transit.
These timing messages contain no transcript, audio, credentials or cache keys.
Physical speaker onset and network transit time require separate measurements.

Entirely zero PCM is unusable input and cannot become a graded attempt. Physical
listening and recognition qualification remain separate from automated tests and
synthetic role simulations. Model decisions, generated dialogue, and TTS
pronunciation require live evaluation; successful media delivery alone does not
prove their semantic accuracy.

## Supported DCS conversation tools

`execute_comm` is shared by every DCS adapter. Its enum is selected from canonical generated
intent identifiers and its arguments are validated before Core dispatch:

- `COMMS.TANKER_REQUEST_REFUEL`
- `COMMS.AWACS_DECLARE`
- `COMMS.AWACS_PICTURE`
- `COMMS.BALL_CALL`
- `COMMS.MARSHAL_CHECKIN`
- `COMMS.GROUND_POWER_ON`
- `COMMS.ATC_INBOUND`

`execute_checklist` is also shared by every DCS adapter. It exposes only canonical checklist IDs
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
npm ci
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
  node scripts/ipc-smoke-peer.cjs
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
The automated suite allocates separate ephemeral loopback endpoints and a control fault proxy.
It checks that a delayed reply yields an unknown timeout while the binding is current.
On disconnect, the coordinator settles the sent request as unknown and the
provider discards delivery after the binding retires. The fixture checks for
one dispatch and no replay on reconnect.

Run the suite from the repository root:

```bash
node scripts/prepare-portable-products.cjs
npm run test:legacy-simulation
npm run test:shared-fixtures
cargo test -p kiki-runtime --no-default-features simulation
```

The product preparation command selects the host target explicitly and records the
actual Cargo-emitted CLI/headless paths, checkout, toolchain, profile and hashes
in `target/ci/portable-products.json`. The simulation verifies that manifest and
uses its headless executable. Rebuild after changing checkout, target directory,
toolchain or executable bytes. `--release` prepares a separate release profile;
the ordinary simulation requires the development profile and supplies no release
qualification. `KIKI_PORTABLE_PRODUCTS_MANIFEST` selects an explicit manifest
path when separate invocations need separate profiles.

Root shared-fixture Vitest session setup prepares the runtime library test executable before
selected `tests/e2e/` suites begin. Focused unit suites perform no peer build.
Each Core fixture verifies the job-local `target/ci/rio-peer.json` checkout,
Rust host/toolchain, no-default feature selection and executable hash before
launching that exact executable; the per-test hook does not invoke Cargo.
An explicit `KIKI_RIO_E2E_PEER_MANIFEST` is verified without regeneration.
`KIKI_E2E_LIVE_CORE=1` with `CORE_WS_URL` and `KIKI_IPC_TOKEN` retains the
explicitly supplied live-peer path. CI can prebuild once with `node scripts/prepare-core-peer.cjs` and
pass the resulting manifest to Vitest; the JSON serialization fixture cannot
replace this executable peer.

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

## Offline native-client qualification

On Apple Silicon macOS, from the repository root:

```bash
git lfs pull
npm ci
npm run test:legacy-offline-native
# Same production peers over TCP loopback (runner adds --tcp)
npm run test:legacy-offline-remote
```

The [runner](tests/sim/native-client.ts) first builds the existing Rust client
test executable with `--no-default-features` and two Cargo jobs. Its bounded build
environment preserves the caller's selected Xcode, offline, incremental-build
and compiler-wrapper controls, including intentional empty wrapper overrides.
The [Apple workload](../docs/ci/pipeline-architecture.md#apple-qualification-workload)
sets those controls for its no-wrapper baseline. Unrelated ambient credential
variables are not inherited by Cargo. It exercises
General against the production Rio process and a separately controlled production
gateway/session with the deterministic native provider. This phase starts no
Core or simulated Core, supplies no Core authentication token, and counts any
attempted control/state/audio connections using TCP sentinels that implement no
Core behavior. General mode/readiness, PTT, measured fixture playback,
interruption, End/fresh Start, stale callbacks and provider/media/Rio loss are
checked through the actual Rust worker. A failed device owner is recovered by
explicit client restart; provider and Rio recovery remain idle until Start.

Training advances only after its current output is fully admitted, the single
fixture drain is measured complete, and Rio acknowledges playback for that turn
while the same operation remains active. Inactive output alone is insufficient;
operation loss fails with bounded private diagnostics before cleanup. This is
test evidence, not a guarantee that a prior hosted startup or authority-loss
failure has been fixed.

For the Core-free phase alone, append `-- --general-only` to the command above.
The default then builds and starts authenticated Core simulation for the
separate DCS regression journey. Both phases use private `/private/tmp`
directories and software media; neither reads provider credentials or normal
app data. Missing prerequisites and unsupported platforms fail the command.
Fixture playback establishes software accounting, not audible output. The
[General qualification boundary](../docs/specs/general-voice-chat.md#qualification-boundary)
owns the distinct real microphone/playback requirement.

| Evidence command | Boundary checked |
| --- | --- |
| `npm run test:legacy-offline-native -- --general-only` | Production Rust/Rio General and Training without Core: startup with zero Core connection attempts, authoritative mode and readiness, PTT, measured fixture output/interruption, End/fresh Start, stale fencing, tool rejection, provider/media/Rio failure and explicit recovery without input replay. Training adds a fixture brief/call/correction/retry/review and fresh drill journey. No microphone or speaker is activated. |
| `npm run test:legacy-offline-native` | Actual Rust/Rio/Core attach, Ready, Start, contiguous 967-sample PTT, recorded Core action, separate Rio/Core rejection, observed outcome, media-pressure End, fresh Start, pending-Start cancellation and 10-second setup timeout; production Rio on the Frontend voice route admits the Rust client with no Integration PCM listener or Core audio connection despite inherited audio settings, and external Rio/Core survive client quit. |
| Historical v2 package suites for transport, session and audio | Owner cases for partial/oversize frames, noncontiguous input, silent peers, bounded queues, output bursts, unseen-output interruption, closure before/after dispatch, correlation loss, retention/expiry, restart loss and stale callbacks. Production startup rejects unsupported selector pairs before allocation; coordinator tests verify retained audio and control-only sockets. |
| `npm run test:legacy-simulation` | Separate Rio/Core process faults, authenticated simulation and no replay. |
| `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=1 cargo test -p kiki-speech --no-default-features ptt_dispatcher::tests::e2e_dispatched_simple_produces_correct_tool_request -- --exact` | Independent Rust local speech/PTT recognition-to-tool path. |

These are software-boundary checks. The [spec qualification record](../docs/specs/native-client-voice-session.md#qualification-record-2026-10-05)
owns the passed live adapter exchange and scoped physical PTT-to-simulated-action/audio
journey; acoustic timing and separate headset/echo qualification remain outside
that baseline's acceptance gates. Native compatibility resources are retired under the
[deployment matrix](../docs/arch/rio-boundary.md#deployment-and-resource-matrix). The OpenAI adapter is not required for this offline
test.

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

Kiki Frontend voice uses a Rio-owned OpenAI adapter and Kiki's existing
Rust/Tauri desktop in client mode, independent of local Core/runtime startup.
Rust owns devices/audio and client transport; the frontend owns presentation.
Airbridge changes are not a delivery dependency. Direct WebSocket is selected for
the first OpenAI adapter. Rio-owned native WebRTC is a future alternative only when
a demonstrated compatibility or media need justifies it, as recorded in the
[provider transport decision](../docs/adr/realtime-provider-transport.md).
Client transport is an independent choice. See [architecture.md](architecture.md) for the
implementation boundaries and [native-client behavior](../docs/specs/native-client-voice-session.md)
for acceptance requirements. The Rio CLI exposes the private gateway when
`RIO_CLOUD_SOURCE=kiki_frontend` selects it at startup.
The bounded live adapter exchange and scoped built-in-device voice/tool round trip
with simulated Core passed. Credential renewal/revocation, sustained reconnect/device
recovery, protected Mac↔Windows Core/DCS, real DCS effects, Windows OpenAI parity,
arbitrary-network behavior and broader headset/echo or acoustic evidence remain
unqualified; the linked spec owns those limits.

## Local native-client gateway

Unix is the default. Explicit TCP selects the same gateway/session instead of
creating another owner; network setup and access belong to the
[remote guide](../docs/ipc/remote-client.md). The local filesystem rules below
apply only to Unix.

The [deployment matrix](../docs/arch/rio-boundary.md#deployment-and-resource-matrix)
owns supported selector pairs and resources. Omitted selectors retain Kiki Integration voice with Grok.
Select `RIO_CLOUD_SOURCE=kiki_frontend` with an explicit provider for the
private local endpoint. `RIO_PROVIDER=openai` selects the direct adapter with
local fake qualification. `RIO_PROVIDER=deterministic` selects a native test
double. Unsupported pairs fail startup before credentials or resource allocation.
The Frontend voice route allocates no Integration PCM listener/output or Core audio socket and ignores
inherited `AUDIO_WS_PORT` and `CORE_AUDIO_WS_URL`.
The gateway does not connect a provider until an explicit admitted Start.
The Unix endpoint currently requires macOS ACL inspection. Kiki Integration
voice remains available on other platforms.
An invalid selection fails startup rather than silently changing provider or voice route.
Use the same absolute Kiki data directory in the desktop and Rio. The
[client IPC owner](../docs/ipc/native-client.md) specifies the socket, permissions
and limits. Operator startup of Rio is sufficient for General/Training; DCS separately uses Core. No daemon
installer, automatic supervisor or new port allocation is required.

### Personal-route credential recipe

For v1, configure an absolute `RIO_CODEX_AUTH_PATH` to the authorized
Codex-managed source. Rio reads it when opening the Integration provider session
or admitting a native operation. Repeated native Start while active reuses the
operation. Codex remains the sign-in and refresh owner.

The adapter must reject unsafe credential sources and prevent other local users
from substituting the file or an ancestor, including through symlinks or ACLs.
Read only a bounded, private regular file; validation and use must refer to the
same opened resource. On Windows use a private regular file on local NTFS owned
by the account running Rio. Reparse points, unsafe ancestor or file grants, and
inaccessible paths fail credential setup. The macOS reader checks mode,
ownership and ACLs. Extract only `tokens.access_token`; never use, log or persist refresh
tokens, copy the store or send provider credentials to desktop or Core.

The selected implementation recipe, supported by the pinned
[Voice Relay credential helper](https://github.com/hyungchulc/voice-relay/blob/edb7598d007afdfbdd7c3cc181cf8ea34a003e4f/Helpers/voice-relay-realtime-credential.mjs)
and [native transport](https://github.com/hyungchulc/voice-relay/blob/edb7598d007afdfbdd7c3cc181cf8ea34a003e4f/Sources/NativeRealtimeAudioTransport.swift), is:

1. POST to `https://api.openai.com/v1/realtime/client_secrets` with the source
   access token as a Bearer header and JSON `{session:{type:"realtime",model}}`.
2. Decode the direct `value`/`expires_at` response or nested `client_secret`
   equivalent. The selected recipe treats `expires_at` as Unix epoch seconds,
   consistent with the pinned helper's `Date.now() / 1000` comparison. Require a
   nonempty value and a valid future expiry; do not guess units or compare epoch
   seconds directly with `Date.now()`. Check eligibility again before connecting.
   The adapter requires at least 10 seconds of eligibility before upgrade and
   uses a 9-second aggregate setup deadline inside the session's 10-second Start
   deadline.
   The bounded live adapter probe recorded below exercised this response recipe.
3. Open `wss://api.openai.com/v1/realtime?model=...` using subprotocols `realtime`
   and `openai-insecure-api-key.<temporary credential>`. Provider model/voice
   remain owned by the existing Rio policy; no model migration is implied.
4. Await configuration acknowledgement before accepting PTT. Release source and
   temporary token references after their required use; redact authorization and
   subprotocol headers from all diagnostics. No provider secret goes to desktop
   or Core. Expiry is admission eligibility, not an invented active-session timer.

Use fixed provider origins, reject redirects and bound credential reads, mint
responses and setup time. The adapter and gateway must coordinate Start deadlines
so a successful provider setup can still deliver its reply. Authentication or
provider loss ends the operation with explicit recovery and fresh Start. Do not
silently remint, resume an old operation or implement competing OAuth refresh.

The external source is implementation precedent, not Kiki live qualification.
Adapter tests must exercise its actual credential reader and setup/cancellation
path with fake credentials, including unsafe files, expiry and late completion.
Then use one separately authorized compatibility smoke: prerecorded PCM,
configuration acknowledgement, synthetic tool/result continuation, audio, cancel
and close. Record observed behavior before claiming live support. No speculative
WebRTC worker or two-transport bake-off is required.

The offline qualification uses private temporary source files and local
HTTP/WebSocket fixtures against the production reader and adapter. It covers mint,
effective configuration, identified tool continuation, paced audio, cancellation,
history truncation, unsafe source rejection and failure cleanup. Clear, cancel and
truncate acknowledgements each have a 1-second bound. The third personal live compatibility
probe passed the adapter criteria below; fixture or adapter success does not
establish physical client qualification.

### Live OpenAI compatibility probe

For offline proof and a separately authorized live check, use these commands from
the repository root after installing Rio's existing dependencies. The live check
requires an authorized personal route:

```bash
cd rio
node -r ts-node/register --test tests/sim/live-openai.test.ts
node -r ts-node/register tests/sim/live-openai.ts --live-openai \
  --auth-path /absolute/private/codex-auth.json
```

The first command is the offline probe regression suite; it uses local fake
transports and never opens the personal route. Run the second command only for
the authorized live compatibility check.

The auth path must be the canonical absolute path to the existing private source;
the probe uses the production credential reader and does not alter that source.
The sole input is the [embedded prerecorded fixture](tests/sim/live-openai.fixture.ts):
nonprivate macOS TTS saying "Request ground power on," sourced from
the checked-in fixture module with its SHA-256 recorded there. It is raw
PCM16LE mono 24 kHz, 39,040 samples (1.6266667 seconds). The probe decodes a fresh
buffer after admission and sends it in bounded chunks. It accepts no media-file
path. Missing opt-in, invalid auth-path syntax, extra flags, and unsupported
platforms fail before credential or network effects. No microphone, speaker, or
Core service is involved. A synthetic result for `COMMS.GROUND_POWER_ON` requests
one continuation. The provider may produce identified audio on its first
response; the probe counts and discards it separately, waits for generation and
drain completion, then reconciles that item at zero played samples before
retiring the response. First-response audio never satisfies the output check.
The continuation must produce nonzero audio, which the probe counts and discards,
then cancels and reconciles at zero played samples. A pass means configuration,
the expected tool continuation, nonzero continuation output, cancellation,
history reconciliation and disconnect were observed.
It does not claim audible playback. The 45-second total deadline and any failure
produce a fixed stage report on stdout with numeric counts; errors, credentials,
transcripts and media are never printed or persisted. Exit status is zero only
for a complete pass.

The current report includes a fixed `failureReason` only on failure and an
`observed` aggregate of safe wire-event counts, a fixed response terminal-status
category, and socket error/close booleans captured before local disconnect. The
first local failure reason is retained through cleanup. `initialAudioSamples`
and `initialReconciled` describe only first-response discard and its history
acknowledgement; `audioSamples` and `reconciled` describe the continuation.
These observations do not reveal provider error details or establish a remote
failure cause; the
allowlisted fields and values live in [the probe source](tests/sim/live-openai.ts).
The first recorded attempt below predates these diagnostics, so its cause
remains unknown.

On 2026-10-05 (Asia/Seoul), the first authorized live invocation of the command above
used the existing private personal credential source without modifying it. The
fixed input was PCM16LE mono 24 kHz, 78,080 bytes / 39,040 samples, SHA-256
`71a6e8155da84683b3bac62ddfc42a7024d3f0a4431f5e27c04bb19facf46558`.
On Apple Silicon macOS 26.6.2 (25G83), source revision
`e9b8b801f9c64ce91ad82b78ad15782ed8190d9c`, Node 26.10.0, npm 12.2.0,
and Rio's installed lockfile (TypeScript 5.9.3, Vitest 4.1.11, ws 8.21.0,
ts-node 10.9.2), the safe report identified route `openai-personal`, profile
`gpt-realtime-2.1` / `marin` / `en` / `ptt`, outcome `fail`, stage `tool`,
elapsedMs `3595`, toolCount `0`, audioSamples `0`, continued `false`,
cancelled `false`, reconciled `false`, disconnected `true`, and exit status 1.
The driver reached connect/configuration return and invoked input append/commit;
the report does not prove provider acceptance of that input or the exact
effective configuration. It gives no failure cause. The probe observed zero
accepted tools and counted zero audio samples; no synthetic-result continuation,
cancellation, or reconciliation succeeded. The 3,595 ms is total probe elapsed
time, not stop latency. No physical journey
followed this attempt.

A second, separately authorized invocation on 2026-10-05 (Asia/Seoul) used
the same fixed fixture, private credential source, route, profile, platform,
devices and installed dependency versions, with source revision
`fb3a549a92ac2a7b368dfac05e12f54f553dd3a0`. Its safe report was
`fail` at stage `tool`, elapsedMs `3813`, toolCount `0`, audioSamples `0`,
continued `false`, cancelled `false`, reconciled `false`, disconnected
`true`, exit status 1, and failureReason `audio_before_continuation`.
Before cleanup it observed providerErrors `0`, responseCreated `1`,
completedToolItems `0`, audioDeltas `1`, responseDone `0`, terminalStatus
`absent`, socketError `false` and socketClose `false`. The local probe
rejected an audio callback before the required tool-result continuation.
One wire audio event arrived, while zero audio samples were accepted and
counted. No completed tool item was observed before stopping; that does not
prove one could never follow. The safe report does not explain why the
provider produced audio. It observed no provider error event or transport
error before cleanup. No synthetic result, continuation, cancellation or
reconciliation succeeded. Disconnect returned and the process exited.
The 3,813 ms is total probe elapsed time, not audible stop latency.
Neither of these two failed attempts activated microphone capture, speaker
playback or Core execution; the later adapter and physical evidence follows.

A third, separately authorized invocation on 2026-10-05 (Asia/Seoul) used
source revision `8eb04bd30ee47645c7d04deff12f2b369a45c5ab`, the same fixed
fixture, personal route and profile. Its safe report was `pass` at stage
`disconnect`, elapsedMs `8634`, toolCount `1`, audioSamples `480`,
initialAudioSamples `67200`, initialReconciled `true`, continued `true`,
cancelled `true`, reconciled `true`, disconnected `true`, and exit status 0.
Before local disconnect it observed providerErrors `0`, responseCreated `2`,
completedToolItems `1`, audioDeltas `13`, responseDone `2`, terminalStatus
`cancelled`, socketError `false` and socketClose `false`. The expected
`execute_comm` proposal for `COMMS.GROUND_POWER_ON` received the synthetic
rejection `PROBE_ONLY`. First-response audio was counted and discarded, then
reconciled at zero played samples before the earned continuation. The
continuation's 480 samples were also discarded; cancellation acknowledgement,
zero-playback reconciliation and disconnect completed. This qualifies the
bounded adapter exchange with synthetic input/result, without devices or Core.
The 8,634 ms is total probe elapsed time, not acoustic stop latency. The two
prior failures retain their separate observations and unknowns.

Four subsequent physical client journeys include two failures, jitter/crackling
in the third and an operator-reported smooth reply in the fourth. The third and
fourth corroborated in-memory simulated Core actions, without real DCS execution. Their
actual-device observations, cleanup, scoped first-Mac acceptance and
non-gating evidence limitations are
owned by the [spec qualification record](../docs/specs/native-client-voice-session.md#qualification-record-2026-10-05).
