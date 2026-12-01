# Rio Testing

## How to Run
Tests are powered by [Vitest](https://vitest.dev/).

```bash
# Run shared fixture and IPC tests from the repository root
npm run test:shared-fixtures
```

## Contract Validation
Rio strictly enforces IPC contracts defined in the [contracts](../../contracts) directory.

```bash
# Validate local implementation against JSON schemas
npm run validate:contracts
```

### Unified-state fixture

The cross-language state-client test and
[`validate:contracts`](../../package.json) need
`contracts/fixtures/unified-state-full.json`. With the default local mode, the
[fixture helper](../../scripts/prepare-unified-state-fixture.cjs) invokes the Rust
producer, so Cargo and the workspace's Rust prerequisites must be available. CI
downloads the current-run Rust artifact first and sets
`KIKI_UNIFIED_STATE_FIXTURE_MODE=artifact`; that mode requires the payload and
its strict provenance. Set `KIKI_FIXTURE_EXPECTED_CHECKOUT` from the independent
CI selection; repository, run/attempt, producer/configuration, schema identities
and payload digest must match before parsing. Missing or mismatched input fails
without generating a replacement. See the
[contract registry](../../contracts/README.md#generated-verification-artifacts)
for the artifact and retention policy.

## Coverage Notes
- **Intent Recognition**: Extensive unit tests for mapping transcripts to `COMMS.*` and `CHK.*` intents.
- **IPC Transport**: Integration tests for `RioCoordinator` connection logic and message framing.
- **Validation**: Ensures that all generated `tool_request` payloads conform to the authoritative schemas.

## Environment Variables
The following variables may be required for certain integration tests (mocked by default):
- `XAI_API_KEY`: Required if running live xAI integration tests.

## Desktop Fallon acceptance probe

The live probe is currently macOS-only; its Rust driver is compiled only for
macOS tests. The offline support checks are portable.

The opt-in [desktop training runner](sim/training-desktop/run.cjs) exercises the
production Training composition, synthetic paced microphone input through the
actual desktop capture/resampler, and physical CPAL/CoreAudio playback. Its
[workload](sim/training-desktop/workload.json) fixes six sessions and 41 cases:
24 normal radio turns, 15 Instructor turns and two interruption probes per cohort.
Acceptance is exactly five cohorts: 120 radio, 75 Instructor and ten probes.
A separate `qualification` stage permits one diagnostic cohort. No historical
qualification result grants approval for a new source revision.

Run these offline checks from the repository root; they do not connect services:

```bash
node --test rio/tests/sim/training-desktop/*.test.cjs
```

These support checks are explicit commands, separate from the default Rio Vitest
selection. Importing the runner has no live effects. No package hook or CI job
starts a paid/live probe.

### Required external inputs

This probe is not standalone from a fresh checkout. Supply the external fixed
recordings archive as JSON mapping each exact pilot text to canonical base64
PCM16LE, mono, 24 kHz. The workload contains all 18 required hashes and sample
counts, plus their provenance. It deliberately excludes the audio bytes. Text or
freshly generated TTS is not a replacement for those exact bytes. Missing,
changed, additional or noncanonical recordings fail admission before cloud
connections. Preserve the external archive with the run evidence.

Build the current desktop test binary with `cargo test -p kiki-desktop --bin kiki-desktop
--no-run`, then use the exact executable path emitted by Cargo. Select an actual
output device supported by that binary. A working configured local MLX Audio
service/model/voice is required; the production provider synthesizes the exact
lesson prefix before any cloud session connects. Silence or unavailable local
speech fails with service-specific guidance.

Use an explicitly authorized Codex authentication file. The probe never searches
other credential stores, copies credentials, or records authentication material.
The following paths are operator-supplied placeholders, not repository defaults:

```bash
export RIO_CONVERSATION_MODE=training
export RIO_CLOUD_SOURCE=kiki_frontend
export RIO_PROVIDER=openai
export RIO_CODEX_AUTH_PATH=/absolute/path/to/authorized-auth.json
export KIKI_TEST_RECORDINGS_PATH=/absolute/path/to/fixed-recordings.json
export KIKI_TEST_DESKTOP_BINARY=/absolute/path/to/current-desktop-test-binary
export KIKI_TEST_OUTPUT_ID='<selected output device id>'
export KIKI_TEST_RUN_DIR="$PWD/.ephemeral/training-acceptance"
export KIKI_TEST_TRAINING_STAGE=acceptance
export KIKI_TEST_COHORTS=5
node rio/tests/sim/training-desktop/run.cjs freeze
```

The freeze requires clean committed source and creates an immutable manifest in a
new run directory under `.ephemeral/`. It binds the source commit, runtime/support
files, the live Fallon lesson card, fixed population, behavior configuration,
external recordings and desktop executable. Review the
manifest and current-source test/branch-review evidence before enabling the live
step. The explicit operator opt-in is the prelive gate; the runner does not
fabricate approval from an older diagnostic journey.

```bash
(
set -C
KIKI_TEST_LIVE_APPROVED=1 TS_NODE_PROJECT=rio/tsconfig.json \
  node -r ./rio/node_modules/ts-node/register \
  rio/tests/sim/training-desktop/run.cjs run \
  > "$KIKI_TEST_RUN_DIR/live.log" 2>&1
)
```

The runner retains every declared turn and semantic mismatch, completing all 205
cases unless a runtime failure prevents continuation. It does not selectively
reroll, restart services, or stop early for a wording failure. Production
cancellation recovery remains unchanged. Local endpoint startup is checked before
MLX synthesis or cloud connections. The runner resolves its temporary directory
to a canonical path, uses a short private directory name and retains the native
endpoint ancestry, permissions, ACL and socket-length checks. Startup failures
include a sanitized phase and an action without exposing raw errors. Never
overwrite an old run directory.
An immutable start marker prevents rerunning a frozen attempt, including one
that failed preflight. The no-clobber redirection above preserves existing logs.
Raw logs, transcripts, manifests and review artifacts are harness-owned private
run evidence and stay untracked.

After all owned resources are cleaned up, the runner rechecks the committed
source, frozen files, lesson card, configuration, recordings and executable. It
emits a run-bound `terminalFreezeAttestation`; verification failure makes the
run exit unsuccessfully. Analysis requires one matching successful attestation
before any acceptance eligibility. Missing or mismatched evidence, including
older logs, permits descriptive statistics only. These admission and terminal
snapshots do not detect a transient edit followed by restoration. Keep source,
configuration and external inputs immutable throughout the run; do not edit or
build while it runs. No continuous mutation detection is claimed.

### Review and interpretation

Extract timing-blinded semantic evidence after each completed cohort. A reviewer
selects the useful phrase using the unchanged
[semantic policy](sim/training-desktop/semantic-policy.json), before timing joins:

```bash
node rio/tests/sim/training-desktop/analyze.cjs blind \
  "$KIKI_TEST_RUN_DIR/live.log" 1 \
  > "$KIKI_TEST_RUN_DIR/cohort-1-blind.json"
```

Repeat with cohort numbers two through five. Each review JSON contains a `cases`
array and copies the completed blind artifact’s `cohort` and `evidenceSHA256`.
The digest binds a unique run identity, reviewed freeze and stable cohort
projection, so an earlier run’s same case IDs cannot qualify this run. Include
case `id`, `correctness` (`pass`, `fail`, or `uncertain`) and, for radio
turns, `firstUsefulPhraseIndex` and `firstUsefulPhraseText`. Review all normal
public speech and private advisory evidence; keep intentional probes separate.
After the run and reviews finish, pass all five review files explicitly:

```bash
set -C
node rio/tests/sim/training-desktop/analyze.cjs audit \
  "$KIKI_TEST_RUN_DIR/live.log" > "$KIKI_TEST_RUN_DIR/trace-audit.json"
node rio/tests/sim/training-desktop/analyze.cjs measure \
  "$KIKI_TEST_RUN_DIR/live.log" \
  "$KIKI_TEST_RUN_DIR/cohort-1-review.json" \
  "$KIKI_TEST_RUN_DIR/cohort-2-review.json" \
  "$KIKI_TEST_RUN_DIR/cohort-3-review.json" \
  "$KIKI_TEST_RUN_DIR/cohort-4-review.json" \
  "$KIKI_TEST_RUN_DIR/cohort-5-review.json" \
  > "$KIKI_TEST_RUN_DIR/results.json"
```

First-sound p95 uses nearest rank 114 of the fixed 120 radio turns. Missing
observations, incorrect useful instructions and ambiguous PCM mappings remain in
the denominator; they are never filtered into a passing result. Useful-phrase
onset and fully-heard values follow actual device cursor crossings and exact
admitted PCM. They are bounds for a selected phrase, not exact useful-word or
acoustic onset, and include device progress polling/release acknowledgement.

The [trace](sim/training-desktop/trace.cjs) distinguishes observe/update attempts,
provider sends, actual socket sends, request settlement and candidate retirement.
It preserves method/Promise/callback identity and adds no listeners. Successful
socket-write callbacks and the initial socket-open event are deliberately
unobserved; a send return is not server receipt. Coverage reports omitted unsafe
payloads, capacity gaps and sink failures. Instrumentation adds overhead.

A latency-only pass is separate from full spoken correctness and independent
cancellation, exact-PCM and cleanup review. `overallAcceptance=null` means the
automated sample gates passed but final adjudication remains; `false` also covers
an incomplete population or diagnostic-only stage. Neither value grants approval
for a deployment or another live run.
