# Kiki Rio

The standalone Go v4 service listens on loopback by default and accepts one
voice client at a time. A [protected General profile](#protected-openai-and-grok-general)
can add an explicit LAN listener and admit
[shared conversation peers](../docs/ipc/rio-voice-v4.md#protected-shared-conversation). Omit `-provider` to use the CLI's deterministic development and
verification provider. It needs no credentials and returns fixed PCM for each
completed General Conversation input. Select a live provider explicitly.
Integration publishes its Core catalog through an authenticated relay.
Desktop builds bundle this Go service.

## Build and run

From a clean checkout, change directory to `kiki-rio/` and use the Go version in
[go.mod](go.mod). The commands work on Windows and macOS independently of the apps.

```sh
go build ./cmd/kiki-rio
go run ./cmd/kiki-rio -listen 127.0.0.1:0 -provider deterministic
```

The process prints its bound address. Use a specific loopback port if a client
needs a fixed endpoint. A second compatible deterministic launch prints the
address of the running managed service on hosts with a native management
adapter. Ctrl+C closes a foreground service.

The built binary is `kiki-rio.exe` on Windows and `kiki-rio` on macOS.

For the deterministic route, use `kiki-rio start` to start or reuse the service
without keeping a launcher open. Use `kiki-rio status` to see the instance and
current standalone roster, and `kiki-rio stop` to confirm shutdown. The
service stays up after the last voice client disconnects. The commands share
one managed service namespace per OS account. An explicit listen address
that conflicts with the running instance returns an error. On Windows use
`kiki-rio.exe`.
Managed macOS builds use the installed Apple SDK through cgo. Without cgo,
the deterministic provider is available through its unmanaged foreground launch.
On Windows and macOS, protected profiles support detached OpenAI and Grok
launches. Frontend and Integration can also supervise a private child. See the [local lifecycle guide](../docs/ipc/rio-local-lifecycle.md).

### Isolated deterministic Rio

Run `kiki-rio --isolated -provider deterministic -listen 127.0.0.1:0` to start
an independent development instance. On Windows use `kiki-rio.exe`. Connect
your v4 test client to the exact loopback address printed by that process. Port
zero lets the OS choose a free port for each invocation. A fixed port that is
already in use fails to bind.

Use Ctrl+C in the launching terminal to stop that instance. Conversation state
lives in the foreground process. This mode opens no management endpoint and
uses no pairing, Core settings, or provider credentials. `kiki-rio status`
and `kiki-rio stop` continue to address the same-account managed service.

### Go caches

From `kiki-rio/`, inspect Go's effective build and module cache directories.

```sh
go env GOCACHE GOMODCACHE
```

Keep the same per-user directories to reuse compiled packages and downloaded
modules across builds and worktrees on the same machine. The Go toolchain uses
these directories directly, so local development requires no access to the
GitHub Actions cache.

### Protected deterministic Rio

On Windows or macOS, start Rio with `kiki-rio start -pairing-profile home-rio`.
Choose a fixed loopback address with `-listen` if clients will reconnect after
Rio restarts. Run `kiki-rio pair-code` from the same OS account. The command
prints the bound address and one-time `XXXX-XXXX` code as JSON for private transfer to the
client. Keep the code out of shell history, shared output and logs. A new code
invalidates the previous one.

Run `kiki-rio pair-list` from the same OS account to list saved installations
by enrollment handle, device and app. Run `kiki-rio pair-revoke <enrollment-handle>`
with the handle from that list to remove the selected pairing and disconnect it.
Automation needs the current handle from `pair-list`. An unavailable or
unknown enrollment makes the command fail. See the
[local lifecycle contract](../docs/ipc/rio-local-lifecycle.md#list-or-revoke-a-paired-installation)
for reply and storage failure behavior.

Run `kiki-rio pair-core-grant <enrollment-handle>` on the Rio host to allow
Core relay negotiation on that installation's next protected connection. Run
`kiki-rio pair-core-revoke <enrollment-handle>` to retire the Core relay and
settle pending calls while keeping the pairing and voice connection. Use the
current handle from `pair-list` after any new enrollment.

Run `kiki-rio command-confirmation-default` to read the saved-command
confirmation default from the ready protected service on this host. Append
`true` or `false` to change the setting. The command prints the current value
as a JSON boolean. A paired app that negotiates the setting can change the same
value from Conversation settings. See the
[local lifecycle contract](../docs/ipc/rio-local-lifecycle.md#read-or-change-the-saved-command-confirmation-default).

Use `kiki-rio lan-enable <private-ip:port>` to expose that protected service on
an explicit LAN address. `kiki-rio lan-status` reports the bound address.
Use it with the one-time code from `kiki-rio pair-code` when enrolling from
another device. LAN is off on a fresh profile. `kiki-rio lan-disable` disconnects
LAN clients and preserves their pairings. See the
[local lifecycle guide](../docs/ipc/rio-local-lifecycle.md#manage-protected-lan-access).

Rio uses the named profile's persistent key on restart. Windows protects keys
and client credentials with current-user DPAPI. macOS uses the current user's
local login Keychain and requires the item to be accessible to the executable
with dialogs disabled. An established profile with missing or inaccessible
state fails closed. An interrupted first host setup can resume with the
original key while the profile is still initializing.
Use a fresh client profile to pair with a different Rio. After a rejected
code, request a new code and retry on the same client profile. If the
enrollment reply is lost, reconnect once with the staged profile to recover
an enrollment that committed. A definitive rejection from the pinned Rio
releases the staged profile for a fresh code. See [protected entry](../docs/ipc/rio-voice-v4.md#protected-entry).

Run the subprocess acceptance on the target OS from `kiki-rio/`, under a user
with no managed Rio running. On macOS, use a login session with access to its
local login Keychain.

```sh
go test -count=1 -v ./cmd/kiki-rio -run '^TestProtectedPairingThroughCLI$'
```

### Protected OpenAI and Grok General

On Windows or a native macOS build, select one provider and a private pairing
profile for the managed service. Supply the existing credential source to the
host process before starting Rio.

- OpenAI reads the private source selected by `RIO_CODEX_AUTH_PATH`.
- Grok reads `XAI_API_KEY` from the host process environment.

Run `kiki-rio start -provider openai -pairing-profile home-rio` for OpenAI.
For Grok, select `-provider grok` with a pairing profile. The same
[local pairing and LAN controls](#protected-deterministic-rio) apply. Each
provider starts a session after an explicit General Start. The client uses
the authenticated v4 stream and the provider credential stays on the host.
The native Frontend registers the General definition before starting voice.
Rio reports `definition_required` until an authorized client supplies one.

### OpenAI personal route

Select `-provider openai` and set `RIO_CODEX_AUTH_PATH` to the absolute path
of a private JSON credential source with a `tokens.access_token` value. The
source must be accessible only to the current user.
The executable reads the source when it admits a new voice Start. Wait for
Start to report readiness before sending audio. In General Conversation, the
same operation retains its provider session across client reconnects. End
closes that session. Training has its own [reconnect behavior](#fallon-training).

In standalone OpenAI General Conversation, say “end conversation” during
push-to-talk to end the active operation. The service stays available for a
new Start. The local provider fixture verifies the tool and operation status
with synthetic PCM. Live spoken acceptance is pending.

Local tests use synthetic HTTPS and WebSocket peers to verify setup, input and
reply PCM, and final pilot and Rio transcripts without credentials. They also
check interruption, exact history truncation and deletion, late
acknowledgments, and provider loss. They verify continuation in the same
operation when the provider session stays usable and the correction remains
unconfirmed.

One live OpenAI smoke test with synthetic input verified two turns, a matching
history-correction acknowledgment for an estimated playback position of zero,
a client reconnect to the same operation, and End. It received both pilot
transcripts and the final Rio transcript for the second turn. The test drained
output into a software sink. Device playback is a separate client
qualification item.

### Independent text turns

[Rio composition](internal/rioapp/session.go) connects the selected provider to
[one session loop](internal/runloop/session.go). Rio can run a text turn before voice Start or while a voice session is
active. The internal [text interface](internal/text/turn.go) uses the
selected service provider. It has no client command of its own.

- OpenAI uses the personal credential source above where platform support
  is built. Each exchange opens an isolated `gpt-realtime-2.1` connection
  with text output and `conversation: none`. It never sends microphone audio.
- Grok uses the same host `XAI_API_KEY` and the fixed `grok-4.7` model on
  [xAI Responses](https://docs.x.ai/developers/rest-api-reference/inference/responses).
  Voice settings do not select the text model. Rio sets `store: false`
  and supplies context directly, without a previous response ID.

Both providers receive the supplied messages, instructions and offered tool
schema. A continuation also sends the call and its approved result. Rio
does not save this exchange to history or Memory. Provider logging and
retention policies still apply. Account access and model availability can
vary. Missing credentials, unsupported providers and transport failures
return an unavailable error. Each request has a 30-second ceiling and
honors earlier cancellation. Invalid, ambiguous or stale replies fail closed.
Rio never retries on another provider.

Run `go test ./internal/voice -run 'Test(GrokTextTurn|OpenAITextTurn|TextTurn)'`
from this directory. The tests use a synthetic HTTP transport and a local
WebSocket peer. They exercise a sample tool call and its continuation.
Live access, model judgment and answer quality remain unverified.

### External Markdown memory

Use the [General editor in Frontend or Integration](../docs/getting-started.md#edit-general-settings)
to personalize the paired Rio. Both clients save directly to Rio. They no
longer capture General preferences in the Markdown queue.

Rio ignores the [retired preference configuration](../docs/tools/kiki-cli-memory.md).
Existing queues remain on disk.

### Grok Realtime Voice

Select `-provider grok` with an xAI API key supplied privately in the
service process's `XAI_API_KEY` environment. An account with Realtime Voice
access is required for the live endpoint. See the
[xAI Voice API reference](https://docs.x.ai/developers/rest-api-reference/inference/voice#realtime).

Wait for Start to report readiness before sending audio. Grok sends its
response after the input commit. Rio binds one reply to the acknowledged
commit and fences retired output. Grok gives the commit and response separate
identifiers. Rio relies on Grok to generate one initial reply per commit in
order. A DCS tool result can continue that turn with a second response.
A client reconnect keeps the same provider conversation while its session is
usable. Provider session loss returns Rio to idle and requires a new Start.

The local Grok tests use a loopback WebSocket peer and the v4 test client.
They exercise setup notices, commit and response ordering, heard-prefix
truncation, item deletion, late acknowledgments, reconnect, and provider
session loss. Live xAI acceptance of the product build remains pending.

### Fallon Training

On Apple Silicon macOS, the build script pins both Kokoro voices at the same
MLX model revision. Tower uses `am_adam` and Instructor uses `af_heart`.
Rebuild the Swift library and install both matching safetensors files.
An older bridge can still serve Tower but lacks the Instructor entry point.
A missing or invalid voice fails its output without substituting the other.
Configure the [OpenAI personal route](#openai-personal-route) for
transcription and one decision per model-led lesson turn.
From the repository root, build the Training distribution
and start its protected General listener:

```sh
bash kiki-rio/scripts/build-macos-training.sh "$PWD/target/macos-training"
target/macos-training/kiki-rio -provider openai -pairing-profile training -listen 127.0.0.1:7202
```

Issue `kiki-rio pair-code` from a second terminal and enroll a
[Training-capable Frontend](#protected-deterministic-rio). Select Flight
Training after configuring the [local materials](#local-fallon-materials).
Start voice and ask for the briefing. Rio keeps the exercise across device
changes. Select voice again after all devices disconnect and request a
repeat. End the Activity to release the lesson. A temporary speech failure
allows a fresh request. Ask for an explanation or a repeat, then resume radio practice.

The executable checks the private credential source at startup. Voice
requires the configured provider and platform role synthesis.

The [v4 protocol](../docs/ipc/rio-voice-v4.md#training) describes playback and
interruption. Synthetic tests establish transport behavior, not live semantic,
device, or physical qualification.

#### Local Fallon materials

The macOS build includes `activity.yaml` and six Markdown files in `fallon-materials/` beside
the executable. This directory is a copy for review. Installation leaves
existing materials and operator repositories alone. If the bundled files
have changed, build into a fresh directory. To inspect just the materials,
run the following from the repository root.

```sh
mkdir -p target/lesson-check
bash kiki-rio/scripts/package-fallon.sh target/lesson-check
find target/lesson-check/fallon-materials -type f
```

Use an existing [operator-managed Secondary](../docs/tools/kiki-rio-sources.md).
No separate content download or new checkout is required. Stop Rio during
initial setup. Ordinary read access alone does not reserve private paths.

1. Review all seven files, including the [activity definition](../docs/specs/rio-memory-sources.md#explicit-activity-definition),
   `lessons/intro/material.md` and the private
   rubric. Compare them with any existing content before copying them into
   the Secondary root. Preserve the relative paths and reconcile local edits.
2. Before upgrading Rio, commit `activity.yaml` and all six revised
   Markdown files together on the intended local
   branch using your normal Git workflow. Installation never performs this
   step or grants access. Rio reads only the approved committed revision.
   Missing or invalid YAML makes Flight Training unavailable. A checkout
   with only the old six files cannot start practice.
3. In the registry named by `KIKI_RIO_MEMORY_SOURCES`, configure the source
   as shown below. Use the absolute checkout root and actual local branch.
   Keep other registrations intact. The distribution folder cannot serve
   as the Git source.

```json
{
  "sources": [
    { "id": "fallon", "kind": "git", "activity": "training",
      "root": "/absolute/path/to/existing-secondary", "branch": "main" }
  ]
}
```

Review the [role assignments](../docs/specs/radio-training-transition.md#lesson-inputs-and-review).
From the executable directory, print the five target identifiers.

```sh
./kiki-rio sources instruction-target fallon common.md instructor
./kiki-rio sources instruction-target fallon instructor.md instructor
./kiki-rio sources instruction-target fallon lessons/intro/guidance.md instructor
./kiki-rio sources instruction-target fallon common.md evaluator
./kiki-rio sources instruction-target fallon assessment/rubric.md evaluator
```

Set `instruction_targets` on that source to the JSON array of approved
identifiers and `allow_instructions` to `true`. Replace the registry atomically.
Keep the rubric out of other readable registrations. Revoke use by setting
`allow_instructions` to `false`. A fresh lesson requires all five grants.
Keep operator edits when updating the lesson. The model can use an
existing card with example dialogue or a card containing just the scene,
facts and teaching criteria. No sentence labels or exact wording are required.
The Primary Agent receives the approved instructions together and chooses
the speaker and line in one Training conversation. Earlier public turns
can inform coaching within provider limits. The radio agencies share the
Tower voice. A request for a repeat generates fresh speech. See the
[practice requirements](../docs/specs/radio-training.md#rt-02--minimal-training-experience).
During registration changes, requests that need lesson materials wait for
the common loader to confirm the pinned revision. If a required source is unavailable,
disabled or revoked, restore access and start a new lesson.

From `kiki-rio/`, run `go test -count=1 ./internal/voice -run '^TestTrainingMaterials$'`
for the [synthetic lesson checks](../docs/specs/radio-training.md#rt-01--self-contained-lesson).
Run `go test -count=1 ./internal/voice -run '^TestTrainingProduct$'`
for both attachment paths with a local Git source and simulated provider.

### Measure reply PCM arrival

Qualify the current standalone listener with a protected Frontend.
Measure from the admitted `utterance_end` write to the first associated reply
PCM on the client clock. Record the candidate, cases and observations.
Measure device handoff and audible playback separately. The desktop RT-06 cohort
is for formal qualification or regression investigation. See
[Radio Training](../docs/specs/radio-training.md#rt-06--desktop-radio-response-latency).

On Windows and macOS, the ignored [live desktop driver](../crates/kiki-desktop/src/client_transport_live_training_driver.rs)
uses an enrolled Frontend profile directory in `KIKI_NATIVE_ENDPOINT` and
`wss://IP:PORT/voice` in `KIKI_RIO_CLIENT_ENDPOINT`. Select a real output in
`KIKI_TEST_OUTPUT_ID` and a directory of prepared mono PCM16LE inputs in
`KIKI_TEST_PCM_ROOT`. Use the `training-start` command before voice `start`,
then send `turn` commands with a case ID and absolute PCM path. Record
`first_audio_frame_ms` from the final utterance write to the socket read
completing the first accepted audio frame. The existing `wire_first_pcm_ms`
includes decoding and playback admission. Use that same endpoint for older
comparisons. Record `handoff_ms` from release to the first non-silent output
callback and `first_pcm_ms` from release to PCM admission. End the activity with `training-end`.

From the repository root run
`cargo test -p kiki-desktop --bin kiki-desktop live_desktop_training_driver -- --ignored --nocapture`.
Set `KIKI_TEST_INVENTORY_ONLY=1` for a device list without playback. For a live
run, unset it and confirm the selected output and volume first. The driver
injects prepared microphone samples and plays the reply on the selected device.
Windows uses the WASAPI output callback and rejects the file-audio fixture.
For an isolated Windows loopback run, set `KIKI_TEST_ENROLL=1` with a dedicated
test profile path. On the `invite` event, supply the one-time pairing code on
private standard input. Keep the code out of commands and logs. An existing
enrollment in that test profile can be reused.

Send one JSON object per line. For example, after `{"op":"training-start"}`
and `{"op":"start"}`, send
`{"op":"turn","id":"brief","path":"D:/lesson/brief.pcm"}`.
Use 24 kHz inputs by default. Preserve `turn_failed` events and timeouts
alongside completed turns. A playback failure reported by Rio can precede
the driver deadline. Finish with `training-end`, `end` and `quit`.

The legacy standalone measurement fixture still checks protocol correlation
against a synthetic peer:

```sh
go test ./internal/voice -run '^TestTrainingMeasurement'
```

## Read-only Markdown sources

Use a local environment and Git repositories you control. Rio Memory trusts
them. It cannot protect against malicious repository or filesystem changes
by another program running with your OS privileges. Restrict access to
the host account and review the branch and remote before enabling transfers.
See the [operator trust boundary](../docs/specs/rio-memory-sources.md#operator-trust-boundary).

These examples describe the current implementation. See the
[registration policy](../docs/tools/kiki-rio-sources.md#registration-policy-and-current-cli)
before choosing a root or relying on automatic refresh.

Set `KIKI_RIO_MEMORY_SOURCES` to a JSON file on the Rio host before starting
the realtime service. Leave it unset to disable lookup. Use absolute Git checkout roots. For example, on Windows use
`D:/Reference/Library` for a root. Adapt these sample paths to existing
repositories on the host.

```json
{
  "sources": [
    { "id": "library", "kind": "git", "root": "/srv/library", "branch": "main" },
    { "id": "guide", "kind": "git", "root": "/srv/guide", "branch": "main", "activity": "tour" }
  ],
  "limits": {
    "calls": 6,
    "sources": 8,
    "query_bytes": 256,
    "entries": 4096,
    "scan_bytes": 8388608,
    "hits": 16,
    "result_bytes": 16384,
    "timeout_ms": 5000
  }
}
```

Use unique IDs of 1–64 letters, digits, underscores or hyphens. Omit
`activity` on Primary to make it available across Activities. On Secondary,
omit it for General or supply an Activity ID to restrict access to that
selection. Supply a short local branch name for each source. For a checkout, install Git with
`--no-lazy-fetch` support on the host path. Rio requires that option to
keep object reads local. Local clones can share Git objects through hard
links or alternates, even across Primary and Secondary. Keep borrowed
objects available to Git. If a read fails, other sources remain usable.
Rio reads committed Markdown anywhere under the registered root,
including subfolders. It ignores uncommitted edits and rejects `prefix`.
Use a unique ID for each registration and at most one Primary. Rio warns
once at startup about shared material, including nested roots and aliases.
Use a main working directory or independent clone. Rio rejects linked
worktrees and subdirectories. Existing linked registrations
remain inactive with a diagnostic until you choose a supported root.
Each ID keeps its own permissions. Disabling one leaves other registrations
eligible. Removing an entry preserves its files and Git history. Keep the
configuration in its own private directory outside source roots. Start with
`{}` for an empty registry. Use one configuration path for all commands.

See [Manage Rio sources](../docs/tools/kiki-rio-sources.md) to inspect
and change registrations or edit a writable Secondary. Rio checks for
registry replacements once a second. A replacement invalidates old results
and may end an affected voice session.

### Activity Instructions

Start with a read-only Secondary in the registry named by
`KIKI_RIO_MEMORY_SOURCES`. For a General guide, register a source without
an Activity restriction. For example, start with this file.

```json
{
  "sources": [
    { "id": "manual", "kind": "git", "root": "/srv/manual", "branch": "main" }
  ]
}
```

Review the repository, branch and document. Run this host command to print
the identifier for that exact target. It leaves the registry unchanged.

```sh
kiki-rio sources instruction-target manual instructions/guide.md assistant
```

Replace the placeholder below with the printed identifier. Save the complete
registry by atomic replacement. The Secondary grants permission and Rio's
General definition separately selects its required documents.

```json
{
  "sources": [
    {
      "id": "manual", "kind": "git", "root": "/srv/manual", "branch": "main",
      "allow_instructions": true, "instruction_targets": ["REPLACE_WITH_TARGET"]
    }
  ],
  "general_instructions": [
    { "source": "manual", "path": "instructions/guide.md", "role": "assistant" }
  ]
}
```

For shared DCS use a separate registration with `"activity": "dcs"`.
Generate its target after setting the Activity. Set
`KIKI_DCS_INSTRUCTION_REFS` on the Integration host to a JSON array such as
`[{"source":"flight","path":"brief.md","role":"assistant"}]`.
Leave the variable unset for no guidance. Update both processes together.
See the [publication rules](../docs/ipc/rio-voice-v4.md#dcs-core-relay).

Rio checks all required documents against the local baseline and the
registry's combined `limits.result_bytes` budget before starting. Check the
Rio log if a start is unavailable. A commit advance alone keeps the target
identifier. Generate a new one after replacing a checkout, branch, source
ID, Activity, role or path. To withdraw use, set `allow_instructions` to
false. Remove the corresponding Activity reference to return the document
to ordinary lookup. See [scope lifetimes](../docs/specs/rio-memory-sources.md#loading-and-replacing-instructions).

Keep the registry directory writable by Rio. Rio stores current approved
designation identifiers in `<registry>.instruction-designations.json` beside
the registry. Keep this file with the registry across restarts. It contains
no Markdown or grants. A revoked guide stays excluded from ordinary lookup
until its last owner removes the reference. For DCS, republish the definition
without that reference. Rio removes the file when no designations remain.
If the file is unreadable or malformed, restore the matching file before
starting Rio. A failed update cannot publish a new designation.

From the repository root, run the following checks. Set
`KIKI_TEST_CORE_REPLAY_BINARY` to the absolute path of the runtime test
executable printed by Cargo before running Go to include Snapshot recovery.

```sh
cargo test --locked -p kiki-runtime --no-default-features --features audio-hardware --lib required_instruction_refs_never_downgrade
go -C kiki-rio test -mod=readonly -count=1 -v ./internal/voice -run '^Test(Instructions|WorldModelNativeReplay)'
```

### Primary registration

To recall long-term memories, add one entry to `sources` like this one.

```json
{ "id": "personal", "kind": "primary", "root": "/srv/personal", "branch": "main" }
```

Leave out `activity` on Primary. Use a dedicated clone for writes.
Rio serves the verified local branch after startup recovery and
[compares remote tips in the background](../docs/tools/kiki-rio-sources.md#registration-policy-and-current-cli).
Only a local save or explicit sync updates the next turn. In-flight replies keep
their original commit while access remains valid. External commits wait
for sync or restart. A failed sync leaves the previous revision in use
if it is still readable. A changed registration invalidates old results.

Set `disabled` to `true` to retain a registration without access. The
default is enabled. Set `permission` to `read_only` (default) or explicitly
grant `read_write`. Lookup never writes. Only a writable, enabled Primary
is eligible for autonomous maintenance. Preserve `rio-primary-pending.json`
in the common Git directory during recovery. A pending correction or deletion suppresses
stale Rio results, even offline or after restart. Other notes remain
available under their own grants. Independent sources may still return
their own copies on a fresh read. Rio sees external Git changes at normal
sync boundaries. Rio never merges divergent branches. Keep `rio-memory-generation` in the same Git directory.
A fresh clone cannot recover local
unpublished changes.

For [Supporting Tasks](../docs/specs/rio-memory-sources.md#supporting-tasks),
set `"disable_maintenance": true` at the top of the Rio source registry
to stop automatic changes while keeping explicit writes. Omit it to resume.
To retain public completions for a client Activity, list its ID in
`"retain_activity_outcomes": ["practice"]` at the same level. The default
list is empty. Rio can summarize a useful public outcome from successful
completion and its public purpose. It excludes private data and raw results.

Try “I hope to fly mainly on weekends. What time is it?” After local completion,
check the configured branch for a tentative plan. The conversation model
selects durable evidence and proposes complete Markdown in one structured
response per snapshot. It decides how to preserve your edits, consolidate
notes and ask about material conflicts. Review its wording in Git history.
Rio filters inputs, enforces permissions and budgets, and checks both the
base and pending changes. It discards stale proposals and can reconsider
fresh content. Rio commits accepted changes locally. Other hosts see them
only after synchronization. During recovery a withdrawn line stays hidden.
An affected note can wait while others proceed. No full scan is required.
Unrelated unreadable, malformed or large files need no cleanup.

Rio runs one job and coalesces one waiting batch. The eight-note, 32 KiB
cumulative input and 30-second limits include Git work and apply per job.
Larger repositories are supported. The next turn uses the last verified revision. Forgetting invalidates old results without banning fresh evidence.
Explicit changes and voice take priority.

For [explicit changes in General and shared DCS](../docs/specs/rio-memory-sources.md#explicit-changes-across-activities),
set Primary to `read_write` on the checked-out branch of Rio's own full
clone. You can also initialize a local repository without a remote. Try
“Remember that I like blue boats”, “Change blue boats to green boats” and
“Forget green boats” in successive turns. Check the local Git log and
Markdown. Try “Record that the panel was blank.” The new file includes
`category: feedback`. Only “Record that the panel was blank and sync it”
also requests a transfer in the same turn. No restart is required. Preserve the Git
metadata, including `rio-primary-pending.json.lock` and private
`refs/rio/pending/` references, for interruption recovery.

For [optional sync](../docs/specs/rio-memory-sources.md#explicit-git-synchronization),
configure one trusted `origin` with the same absolute path or network URL
for fetch and push. Use noninteractive access. Transport uses an isolated
Git configuration. Push shares **all committed history** on this branch,
including previous versions of forgotten notes. Choose a private remote.

- “Pull course” fast-forwards the branch registered for the `course` source
  when possible. A read-only Training source can receive this request in General.
  Its documents remain available only in Training, starting next turn.
- “Push personal” sends committed history only from `personal` if writable.
  A read-only source reports `push_denied`.
- “Sync my Memory repositories” checks all enabled sources. Rio reports each
  result separately. A local-only source adopts its current commit without
  contacting a remote. A failed remote check keeps the previous revision.
- “Remember that I prefer blue boats and sync it” saves locally and syncs only
  the Primary where Rio saved the new commit.

Use the exact registration ID for one source. If Rio cannot identify it,
clarify the ID. Before applying an update Rio checks the selected branch,
working directory, remote, permissions and unsaved work. Finish edits or
restore the registered checkout before retrying a blocked source. Git handles
locking and conflicts. Request another sync to pick up later external changes.
A slow remote can time out without canceling the remaining sources.
If Rio reports `pulled_pin_unavailable` or `pushed_pin_unavailable`, Git
completed the transfer. Check the local checkout and its permissions
before asking Rio to use the new revision.

If both sides advanced, merge in your own workspace, publish a descendant
of both tips and request another pull. You can fetch the Rio branch from
its local clone into your workspace. Keep the Rio checkout clean and on
the selected branch. Finish interrupted Git operations and preserve any
unexpected edits before retrying. A failed sync leaves local commits usable.
Older pending remote work is never pushed automatically. Check existing
receipts and pending references before migrating an unfinished checkout.

The example shows the defaults. Omit any limits to use their defaults.
Calls include retries and follow-ups. Set `calls` to 3 for a shorter
list, search and read exchange. Budgets cover distinct sources, bytes per
query, entries visited, bytes scanned, matches, aggregate result bytes and
elapsed lookup milliseconds. A partial result means incomplete coverage.
Check the source and retry with a narrower query. A stale read requires
another search.

Ask about a section, then ask a follow-up in the same conversation.
On replacement, a realtime session receives up to 16 KiB of recent eligible
conversation entries. A completed public Activity check contributes only
its identifier and success status. Activity speech, instructions, raw
tools and expired material stay out. Choose
**New Conversation** to start with empty working context.

[Memory source behavior](../docs/specs/rio-memory-sources.md) describes
history, Activity expiry and the synthetic verification cases.

## Configured DCS route

Use Kiki Integration with its verified supervised Rio or a paired Rio with a
separately granted Core relay. Select the Integration Core activity. Integration
publishes the definition, current context and tool catalog. It validates and
submits scoped calls through the Core it owns. For manual operator diagnostics,
use the [Core tool contract](../docs/ipc/core-rio.md#shared-dcs-tool-contract).
See the [protected relay protocol](../docs/ipc/rio-voice-v4.md#dcs-core-relay)
for publication, dispatch and settlement.

| Previous entry point | Supported replacement |
| --- | --- |
| Unpaired OpenAI or Grok, including managed OpenAI | Start with a pairing profile and enroll a native Frontend, or use **Run General Rio** in Frontend. |
| `--connect-core` | Launch Integration with a verified relay and select its Core activity. |
| `--mode training` | Start the Training-enabled OpenAI executable with a pairing profile and select **Flight Training** in the native Frontend. |
| `kiki-rio flight-notes` | Transfer the retained records and use [`kiki-cli flight-notes`](../docs/tools/integration-flight-notes.md). |

Default and `--isolated` still provide device-free deterministic fixtures.
Lifecycle and pairing commands continue to manage the protected service.

### Qualify the protected launchers

Build the normal product from the repository root. On Windows, use an
absolute `KIKI_TEST_RIO_PRODUCT` pointing to this product for the native
supervision and pairing tests. Run the managed tests from an OS account with
no active Rio. For native definition checks, set
`KIKI_TEST_BASE_DEFINITION_FRONTEND` to the built desktop test executable.

```sh
go -C kiki-rio build -mod=readonly ./cmd/kiki-rio
cargo test --locked -p kiki-desktop --bin kiki-desktop --no-default-features --no-run
go -C kiki-rio test -mod=readonly -count=1 -v ./cmd/kiki-rio -run '^TestFrontendNativeAcceptedSocketAndPipeEOF$'
go -C kiki-rio test -mod=readonly -count=1 -v ./cmd/kiki-rio -run '^TestProtectedPairingThroughCLI$'
```

Build the runtime test executable with `audio-hardware` and set
`KIKI_TEST_CORE_REPLAY_BINARY` to its absolute path. The condition and
[mission timer](../docs/specs/interaction-model.md#mission-timers) replays send
World Model updates to Rio. The timer replay expects one scoped write
permit, no Integration reminder and one spoken reminder from Rio.
The flight note replay exercises scoped pagination.
Verify that all three tests print `PASS`. A missing executable
causes a skip and leaves the replay unverified.

```sh
cargo test --locked -p kiki-runtime --no-default-features --features audio-hardware --lib --no-run
go -C kiki-rio test -mod=readonly -count=1 -v ./internal/voice -run '^TestIntegration(ConditionNotice|TimerNotice|FlightNotePagination)NativeReplay$'
```

For the Training selection check, use a Training-enabled product and set
`KIKI_TEST_CLIENT_ACTIVITY_FRONTEND` to the desktop test executable. Set
`KIKI_TEST_RIO_TRAINING_AUTH` to an absolute, private synthetic credential file
containing exactly `{"tokens":{"access_token":"kiki-inert-qualification"}}`.
Run the protected pairing test with no base-definition fixture selected. The
Training case checks selection, client disconnect, and End after reconnect
without a model call or media device.

### Verify with the native Core fixture

Build the fixture from the repository root:

```sh
cargo build --locked -p kiki-headless --no-default-features
```

Set `KIKI_RIO_TEST_CORE` to the absolute path of the built `kiki-headless`
executable, including `.exe` on Windows. Run from `kiki-rio/`:

```sh
go test -count=1 -v ./internal/voice -run '^TestDCS'
```

The tests launch the native Core fixture with temporary loopback ports and use a
local simulated voice provider. They cover current, stale and unavailable
observations, Core execution and rejection with fixture-provided authority,
trace retention after End, and General and Training command isolation. The
unverified-client case rejects a provider proposal that echoes a routing hint. Lifecycle checks exercise mission
replacement while idle and during input commit, plus stale response retirement
within a mission. This exercises the service and
simulated Core IPC without DCS, audio devices or an external voice account.

## Private pairing persistence

The internal pairing store writes a single bbolt snapshot. Redeeming a code
consumes it and records the installation in the same transaction. A confirmed
rollback retains the previous snapshot.

If a commit outcome is uncertain, the store blocks writes. The host owner closes
the old handle, opens the same authoritative database with a new handle, and
asks the store to compare the recovered snapshot with the previous and proposed
states. Writes resume only after a complete match. An invalid or unexpected
snapshot keeps writes blocked. The host owns the database path, access
permissions, initialization and handle lifetime. The protected service stores
opaque verifiers, installation IDs, expiry and installation labels in bbolt.
Its identity key and the client credential use the platform secret storage
described above.

From `kiki-rio/`, run the pairing tests against temporary bbolt files:

```sh
go test -count=1 ./internal/pairing
```

The five shared transition scenarios close and reopen the same file at each
restart and after the final step. Separate tests cover concurrent redemption,
confirmed rollback, and recovery from injected uncertain outcomes.

## Verify the first conversation

```sh
go test -v ./internal/voice -run TestGeneralRoundTrip
go test -count=1 ./...
go vet ./...
go mod tidy -diff
```

`-count=1` runs the tests again while allowing Go to reuse compiled packages.
On a toolchain that supports the race detector, run the race tests fresh too.

```sh
go test -race -count=1 ./...
```

The round-trip test starts a listener on an ephemeral TCP port and uses a test
client without an API key or audio hardware. The client submits distinct PCM
frames, checks the deterministic reply samples and final count, and reports
device drain.

It checks that playback becomes inactive in the still-open operation before End. It
starts a second operation on the same connection, then shuts down the server
independently.

Go tests read the [shared wire cases](../contracts/fixtures/rio-voice-v4.json)
directly. The Go decoder checks the client direction. The repository contract validator
also checks server messages and the declared scenario data. Device capture,
cockpit fallback and Rust client scenario execution belong to later stages.
See the [v4 protocol](../docs/ipc/rio-voice-v4.md) and
[wire profile](../contracts/rio-voice-v4.json).

CI checks formatting with `gofmt -l .` (empty output), builds and tests the module on
Windows and macOS, and runs fresh race tests on macOS.

### Agent-driven General conversations

Build the [test driver](internal/voice/agent_harness_test.go) from
`kiki-rio/`. It runs the Go voice service with an in-process shared v4
attachment and a software playback sink. It exercises actual utterance
admission, provider sessions, Memory tools and Supporting Tasks. Pairing,
microphone capture and physical playback remain separate checks.

```powershell
go test -count=1 ./internal/voice -run '^TestAgent'
go test -c -o "$env:TEMP/rio-agent.exe" ./internal/voice
$env:RIO_AGENT = '1'
& "$env:TEMP/rio-agent.exe" '-test.run=^TestRioAgent$' '-test.timeout=15m'
```

Keep the process open. Write one UTF-8 JSON object per line to stdin and
read one reply per command. The Go runner prints its own final PASS or FAIL
after shutdown. Check each reply's `ok` and `error` fields independently.
This Windows example uses local speech synthesis and the keyless deterministic PCM
fixture. The fixture exercises transport only.

```jsonl
{"command":"start","provider":"fixture"}
{"command":"say","text":"What color is the lobby bench?"}
{"command":"wait-idle"}
{"command":"status"}
{"command":"new-conversation"}
{"command":"restart"}
{"command":"stop"}
```

On any supported host, replace `text` with `pcm` containing base64-encoded
24 kHz mono signed 16-bit little-endian samples without a WAV header.
Limit input to 20 seconds or less. Windows text uses the default desktop
voice and accepts up to 512 UTF-8 bytes. Check the pilot transcript for
recognition errors.

For a paid trial, **before launching** set `RIO_AGENT_LIVE=1` and configure
the selected [provider](#protected-openai-and-grok-general). Use only
synthetic data. Start with `{"command":"start","provider":"openai"}`
or select `grok`. Live runs stay outside normal CI. Each process allows
16 utterances, six session starts including restarts and new conversations,
and 48 response or background model dispatches. Set spending limits on
the provider account as well. Dispatch counts do not measure currency.

Each process owns a fresh writable `primary` with a fictional station guide
and a bare `remote`. Record both paths from the reply. A new conversation
resets shared history. Restart rebuilds the service in process.
`{"command":"switch-provider","provider":"grok"}` rebuilds it with the
other adapter. All three keep the test repositories. Inspect them before
stop or EOF removes them. After an operation failure, inspect Git before
starting again. Never resend an uncertain write automatically.

#### Memory trial

1. Ask Rio to remember a fictional project name. Record the pilot and Rio
   transcripts, tool names and statuses. Wait for idle after each turn.
   `Busy` includes pending observation verification and queued maintenance.
   `Maintenance` gives the last background outcome in this service and
   `SyncPending` reflects maintenance awaiting a local revision.
2. Inspect `git -C <primary> log -1 -p main` and the working files. Verify
   that `git -C <remote> rev-parse main` stayed unchanged. A correction
   or removal can end the operation with a content-free receipt and
   `operation_ended: true`. Continue in the same conversation.
3. Recall after a new conversation and restart. Correct, forget and search
   without restarting or syncing between turns. Request a push and compare
   both branch tips. Compare recall across providers.
4. Mention a durable project decision naturally. Contrast it with a
   one-off preference and an explicit request to avoid retention. Inspect
   the resulting commits and record model selection separately from
   whether Rio enforced permissions and committed the intended changes.
5. Edit the guide in a separate clone of the temporary remote, commit
   and push to its main branch. Request a pull, then ask about
   the changed detail in a fresh conversation. Record provider failures,
   ambiguous requests and skipped cases explicitly.

### Windows race detector

Run this check on native Windows x64 when changing Windows-specific file
handling, permission handling, or concurrent session cleanup. Use an up-to-date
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

## Install and qualify macOS Training synthesis

The [Training build script](scripts/build-macos-training.sh) builds the ordinary
arm64 cgo Rio command and its [Swift package](native/kokoro/Package.swift).
Use Go from [go.mod](go.mod), Xcode with Swift 6.3 or later, and the Metal
Toolchain component (`xcodebuild -downloadComponent MetalToolchain`). The
package pins mlx-audio-swift v0.2.1. The script verifies SHA-256 digests for
the model, voice and English pronunciation resources. It reuses matching
files from the destination or Hugging Face cache and downloads missing files
from pinned revisions. The local Training synthesizer runs without a Python
installation or a model server.

Install the output directory as a unit. Rio locates the native library and
resources next to its executable. To use a separately built Rio, including
`go run`, set `RIO_TRAINING_SWIFT_DIR` to the absolute path of that directory.
Rio opens the selected voice when it synthesizes a reply. If you receive
`activity_playback_unavailable`, check the diagnostic in the Rio terminal.

- For missing model, voice or English pronunciation (G2P) data, restore the
  affected files from the matching distribution. Retry with PTT if voice
  remains active. If voice ended, start voice again before retrying.
- If Rio has already loaded an incompatible `libKikiKokoro.dylib`, the library
  stays loaded for the lifetime of the process. End any active Training session,
  then press Ctrl+C in Rio’s terminal. Install the Rio executable, library and
  resources together from the same build. Relaunch the
  [foreground Training listener](#fallon-training), reconnect and select Start.


Native calls run one at a time. A canceled caller can leave immediately while
an active GPU call finishes. Rio discards canceled audio and keeps the native
model alive until the call returns. The next synthesis waits for the previous
model to retire. Rio controls the lesson lifetime independently of the speech backend.

Dialogue that exceeds one Kokoro context window is synthesized in word-bounded
chunks within Rio’s existing 60-second PCM limit.

To exercise real Swift synthesis, cancellation, and concurrent callers, run
from the repository root after building the distribution:

```sh
export RIO_TRAINING_SWIFT_DIR="$PWD/target/macos-training"
(cd kiki-rio && KIKI_TRAINING_SWIFT_QUALIFY=1 go test -race -count=1 -v ./internal/voice -run '^TestSwiftTraining')
```

The Swift checks exercise the packaged synthesis backend. The timing fixture
below uses a generic client-driven drill with inert provider and synthesis
peers. It checks incremental playback over loopback. For the Fallon product
paths use `TestTrainingProduct` and the
[protected desktop driver](#measure-reply-pcm-arrival) on Windows or macOS.

```sh
(cd kiki-rio && go test ./internal/voice -run '^TestTrainingOwnerTiming$')
```

## Qualify Windows Training synthesis

The Windows amd64 Training provider can be built with local CUDA synthesis.
Run it on an NVIDIA host with the `training_cuda`
build tag, `CGO_ENABLED=1`, and a Windows-compatible C compiler such as LLVM
MinGW. The normal Go build and the macOS build do not require these tools.

Set `RIO_TRAINING_CUDA_DIR` to the absolute provisioning directory described
below. Build with `go build -tags training_cuda ./cmd/kiki-rio` and start
`kiki-rio.exe -provider openai -pairing-profile training`
with the [Training provider configuration](#fallon-training).

Rio keeps the first successfully initialized ONNX Runtime environment and
its CUDA dependencies loaded until process exit. Restart Rio before changing
the runtime directory or replacing DLLs. Each role still opens and closes
its own model session and English frontend. This avoids unloading providers
between turns at the cost of retaining DLL mappings and runtime memory
while idle. It does not establish the cause of earlier access violations.
To check provider residency
between roles, cancellation and recovery, set `KIKI_TRAINING_CUDA_QUALIFY`
as below and run
`go test -count=1 -tags training_cuda -v ./internal/trainingcuda -run '^TestCUDA(RuntimeLifetime|InferenceRetirement)$'`.
Stop all testing on the first access violation. Do not retry.

Create a local qualification directory with the following layout.

| Path | Required contents |
| --- | --- |
| `runtime/` | AMD64 Microsoft Windows GPU ONNX Runtime 1.26.0 core, shared provider and CUDA provider DLLs. Put the CUDA 12.8 and cuDNN 9 runtime DLLs and their dependencies in this directory. Install a compatible NVIDIA driver and x64 Visual C++ runtime. |
| `english/` | The eSpeak NG DLL and its matching `espeak-ng-data` directory. Qualification used the Windows files from `espeakng-loader` 0.2.4. |
| `assets/` | The pinned b96 ONNX file, `tokenizer.json`, and the `am_adam.bin` and `af_heart.bin` float32 style matrices. |
| `fallon-clearance.txt` | Actual Fallon clearance text for both normal and slow synthesis. |

The model and voice are from [msgflux b96 revision 31b4170](https://huggingface.co/msgflux/Kokoro-82M-streaming-onnx/tree/31b41705192e128512e27276ee0dc1bb197a2cc1).
Provision the unmodified `kokoro-82m-streaming-b96-fp16.onnx` and extract the
`am_adam` and `af_heart` entries of `voices.npz` to the corresponding
`.bin` files, each with 510 by 256 little-endian float32 values in row-major
order. The original Tower matrix stays unchanged. Both platforms use the
same voice data. Do not interchange the raw and safetensors containers. The tokenizer is the Kokoro v1.0
[tokenizer at revision 1939ad2](https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/blob/1939ad2a8e416c0acfeecc08a694d14ef25f2231/tokenizer.json).
The backend checks the SHA-256 of the model, tokenizer and selected voice at open.
The Windows adapter renders eSpeak's syllabic n (n plus U+0329) as `ən`
using the pinned vocabulary. Other unsupported phones fail synthesis.
The [b96 model card](https://huggingface.co/msgflux/Kokoro-82M-streaming-onnx/blob/31b41705192e128512e27276ee0dc1bb197a2cc1/README.md)
specifies raw 24 kHz floating-point output. Reject non-finite samples.
When speech exceeds PCM full scale, divide the entire utterance by its peak
absolute amplitude before conversion. This preserves relative levels
across chunks without boosting quiet speech or clipping individual samples.

Set `KIKI_TRAINING_CUDA_QUALIFY` to the absolute qualification directory and run
`go test -count=1 -tags training_cuda -v ./internal/trainingcuda -run TestFallonOnCUDA`.
Run `go test -count=1 -tags training_cuda -v ./internal/trainingcuda -run TestFallonRoleVoices`
for both voices, including syllabic n, peak handling and missing-asset checks.
For a synthesis-only lifecycle check, run
`go test -count=1 -tags training_cuda -v ./internal/voice -run '^TestCUDAActivitySpeechLifecycle$'`
with the same local directory. This exercises both voices with idle gaps
and no model service or device output. Keep historical incident inputs
and the diagnostic collector in the separate
[merge assessment](../docs/specs/radio-training.md#merge-acceptance).
Stop on a native exception without retrying.

The original probe emits separate normal and slow PCM WAVs and the ORT node execution
profile. Verify audible speech and the last words at both speeds. Check
that all executed model nodes belong to CUDA, with zero CPU or unlabelled
model nodes. The [Sonic sources and license](internal/trainingcuda/sonic/README.md)
apply only to the slow repeat. Playback interruption and Training status
use the v4 Training provider and the client's normal PTT input path.
## Qualifying publication replacement with a fixed Windows executable

Run the opt-in live test on one Windows PC with an English speech voice, an
available managed Rio slot and credentials for both providers. It sends synthetic
speech to the selected provider. The Core replay supplies its own observations
and clock on loopback. No DCS installation or microphone is required.

1. Build the normal Rio executable once. Set `KIKI_TEST_RIO_PRODUCT` to its
   absolute path. From the repository root run `cargo test -p kiki-runtime
   --lib --no-run` and set `KIKI_TEST_CORE_REPLAY_BINARY` to the resulting
   Rust test executable.
2. Set `KIKI_TEST_CATALOG_PCM` to an empty working directory. Run Windows
   PowerShell with `-File kiki-rio/testdata/catalog-speech.ps1 -OutputDirectory`
   followed by that directory. The script writes three 24 kHz mono PCM files.
3. From `kiki-rio`, set `KIKI_TEST_LIVE_ADAPTER=openai` and
   `RIO_CODEX_AUTH_PATH` to the private Codex auth file. Run
   `go test ./cmd/kiki-rio -run '^TestLiveProductCatalog$' -v -count=1`.
   Repeat with `KIKI_TEST_LIVE_ADAPTER=grok` and the configured `XAI_API_KEY`.
   Retain each run's executable hash, runtime identities, calls, results and
   exit status. A provider disconnect makes that run incomplete.
4. With the same executable run `go test ./cmd/kiki-rio -run
   '^TestProtectedPairingThroughCLI$' -v -count=1` to exercise the grant and
   feature negotiation across reconnects.

The shared conversation retains its base protocol. The two publication
features are `device-capabilities/2` and `scoped-relay/1`. Integration's
protected reader and Desktop's device publisher (also shared by the iOS
frontend) gate publication on the selected features. Rio's hello selection,
receiver dispatch and saved-action prerequisites are exercised by the pairing
test. The shared conversation schema and its fixture corpus admit the v2
envelopes. Old publication frames have explicit rejection coverage. See the
[wire reference](../docs/ipc/rio-voice-v4.md) for production messages.

The live run covers provider-selected calls. The adapter tests
`TestPublicationReplacementUpdatesProviderToolSets`,
`TestCoreRelayReadSpeechRetiresWithPublication` and
`TestCoreRelayWithdrawSettlesEveryRevision` control late model events, playback
and settlement ordering. The Desktop and Integration tests
`device_catalog_edits_and_refresh_share_the_live_attachment` and
`device_clock_and_verified_core_replace_independently_on_one_peer` exercise the
actual app publishers. `TestSavedRefreshUsesOneExplicitRequest` covers the
local and remote save race. Shared-codec results on Windows do not establish
live iOS or macOS UI behavior.
