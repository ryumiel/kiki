# External preference memory

A paired Frontend or Integration General conversation can read a typed reply
preference from Git. Use a SHA-1 repository, a non-rewriting branch and a
regular UTF-8 Markdown file of at most 16 KiB. Include exactly one line with
`Reply detail: brief` or `Reply detail: detailed`. The reader sends only the
fixed style instruction derived from that value. Markdown inspection tasks
use their own source and lifecycle.

## Configure the source

Store the configuration in an access-controlled directory. Use absolute
paths with forward slashes on Windows. For a local synthetic fixture, use
an absolute repository path and omit `ssh`.

```json
{
  "repository": "ssh://git@memory.example.net/owner/rio-memory.git",
  "branch": "main",
  "path": "preferences/replies.md",
  "state_file": "/absolute/private/native-memory.json",
  "ssh": {
    "identity_file": "/absolute/private/memory-read-key",
    "known_hosts_file": "/absolute/private/memory-known-hosts"
  }
}
```

Set `KIKI_MEMORY_CONFIG` for the Windows or macOS native application process
before opening it. The client uses a read-only SSH key and verifies the
server's host key from the configured known-hosts file. Give the operator's
separate CLI configuration the same repository, branch, literal Markdown
path and state file. An operator who can publish also sets `publisher`
with `name` and `email` for Git attribution and uses a separate write identity.
On the server, restrict that identity to the designated branch and Markdown
path. Give publisher access to one designated machine during a transfer.
The reader's capture file sits beside the queue as `<state_file>.capture`.

The reader refreshes in the background and retains the last accepted snapshot
during a failed refresh. Queue status shows the reader's latest refresh outcome
alongside the age of its retained snapshot. A refresh replaces the General definition for
later admissions. A turn records a preference only when its admission fact
matches the native author's published revision and source token. The capture
store retains up to 64 recent observations. Submission pins the observation
in the candidate so provenance survives retention.

## Queue and settle a proposal

For a repository scope with no existing memory writer or queue, run
`kiki-cli memory --config "$NATIVE_CONFIG" init`. For a legacy scope, follow
the transfer procedure below. The standalone command works without Core,
Rio or audio devices.

```sh
kiki-cli memory --config "$NATIVE_CONFIG" observations
kiki-cli memory --config "$NATIVE_CONFIG" status
kiki-cli memory --config "$NATIVE_CONFIG" submit --id reply-detail-1 --base "$OBSERVED_COMMIT" --source "$SOURCE_TURN" --issue https://github.com/example/synthetic/issues/1 --detail detailed
kiki-cli memory --config "$NATIVE_CONFIG" reconcile-once
kiki-cli memory --config "$NATIVE_CONFIG" status reply-detail-1
```

Use the observed commit and ID from the same observation. Submission
queues the candidate for manual reconciliation. `reconcile-once` processes
at most one candidate with a 60-second Git budget. It checks Git history
for a matching receipt and compares the remote head with the candidate's
observed base before any push. An interrupted push retains its unconfirmed
commit. Ask the reconciler to check history, then use
`kiki-cli memory --config "$NATIVE_CONFIG" retry reply-detail-1` if the
candidate is `unavailable` and you want to authorize a new attempt with the
same evidence. Stale or invalid candidates require a fresh proposal.

## Transfer legacy Go state

Build `./cmd/kiki-rio` from the
[transfer-aware pre-cutover revision](https://github.com/ryumiel/kiki/commit/4debf322a630b64470edecea7e8310a3c218f05a) in a separate checkout.
Use that executable for the legacy `kiki-rio` commands in both directions.
Stop the legacy worker and keep its database as a backup. With
`KIKI_RIO_MEMORY_CONFIG` set to the legacy configuration, inventory
`kiki-rio memory status` and `kiki-rio memory observations` before release.
On the designated destination, reserve the new queue. Pass the reservation
file to the legacy host before release. Go checks the scope and digest
before freezing its queue.

```sh
kiki-cli memory --config "$NATIVE_CONFIG" prepare-import > reservation.json
kiki-rio memory release reservation.json > forward.json
kiki-cli memory --config "$NATIVE_CONFIG" import forward.json
kiki-cli memory --config "$NATIVE_CONFIG" status
kiki-cli memory --config "$NATIVE_CONFIG" observations
```

The Go release takes the worker lock and freezes the legacy queue before
exporting. If output was interrupted, repeat the release with the same reservation file.
Transfer `forward.json` privately to the designated publisher machine. The
native configuration must use the reserved state file and match the exact
repository, branch and path from the legacy configuration. Import checks the
bundle digest, rejects a conflicting queue and can be retried with the same
bundle. Compare the pending count, source observations and representative
candidate status before granting the native CLI write access. Keep the Go
worker stopped and remove its publishing credential from any running
deployment. Legacy binaries predating the release protocol can ignore the
freeze marker.

After migration, start Rio with `KIKI_RIO_MEMORY_CONFIG` unset. The native
application reads with `KIKI_MEMORY_CONFIG`, and only the operator invokes
`reconcile-once`.

## Reverse the transfer

Stop the native reader and operator processes. Set `REVERSE_ID` to a new
32-character lowercase hexadecimal value. The native release freezes the
queue and preserves the current records and captured observations in the
reverse bundle.

```sh
kiki-cli memory --config "$NATIVE_CONFIG" release reverse.json --transfer-id "$REVERSE_ID"
kiki-rio memory restore reverse.json
kiki-rio memory status
kiki-rio memory observations
```

Move the bundle privately to the legacy host if needed. Restore only to the
frozen Go queue that issued the forward export. Verify representative records
and counts, keep the native publisher disabled, then restore the legacy
publisher's access and restart that worker. Retain both stores and bundles
until reconciliation is complete.

The [versioned transfer contract](../../contracts/memory-transfer-v1.schema.json)
defines the portable payload. The
[legacy migration test](../../kiki-rio/internal/externalmemory/transfer_test.go)
exercises an isolated Git repository and synthetic records with
`KIKI_NATIVE_MEMORY_CLI` set to the absolute path of a built `kiki-cli`.

```sh
go -C kiki-rio test ./internal/externalmemory -run '^TestLegacyMemoryNativeMigration$'
cargo test -p kiki-memory
```

## Preference retirement

The commands above describe the current Git-backed implementation.
[General response detail](../specs/shared-rio-conversation.md#general-response-detail)
specifies the proposed replacement and its turn-by-turn acceptance test.

### Reproduce the current baseline

From the repository root with the [build prerequisites](../getting-started.md)
installed, unset `KIKI_MEMORY_CONFIG` and `KIKI_RIO_MEMORY_CONFIG` in the
test process. No preference repository or publisher is required.

```sh
cargo test --locked -p kiki-desktop --bin kiki-desktop typed_preference_admission_keeps_snapshot_a_after_snapshot_b_refresh
go -C kiki-rio test -count=1 -v ./internal/voice -run '^TestGeneralDefinitionCapturesRevisionAcrossRealtimeAdapters$'
# Windows only
cargo test --locked -p kiki-desktop --bin kiki-desktop owned_start_keeps_its_token_across_general_registration
# macOS only
cargo test --locked -p kiki-desktop --bin kiki-desktop v3_start_snapshots_prompts_for_general_and_dcs_only
# Both platforms
go -C kiki-rio test ./cmd/kiki-rio -run 'Test(CommandProtectedProviderDispatch|ProtectedRealtimeRejectsLegacyMemoryConfig|RetiredLaunchersRejectBeforeProviderSetup)$' -v
```

Check that each applicable Rust filter runs one test. The first supplies
synthetic revisions and checks that admission retains A after refresh to B.
The [realtime adapter test](../../kiki-rio/internal/voice/base_definition_test.go)
replaces A with B after admission. Check both OpenAI and Grok subtests for
the original source token and instructions. The platform checks cover
separate behavior. Windows follows the Start operation through registration
and cancellation. macOS checks the legacy Start prompt payload.
The command tests exercise provider dispatch with
injected configuration, rejection of the legacy realtime setting and the
retired command diagnostic. These tests do not exercise app persistence.

For a Windows startup check without a Git source, build the native test
binary and set `KIKI_TEST_BASE_DEFINITION_FRONTEND` to the absolute
executable path Cargo prints. A skipped test gives no evidence.

```sh
cargo test --locked -p kiki-desktop --bin kiki-desktop --no-run
go -C kiki-rio test -count=1 -v ./internal/voice -run '^TestNativeGeneralDefinitionThroughRealtimeTool$'
```

The [protected native fixture](../../kiki-rio/internal/voice/base_definition_windows_test.go)
pairs a fresh client in a temporary directory named `A` and omits the Git
configuration. It checks the captured profile in `response.create` and the
matching source after playback. To inspect the default, break at the
`instructions` assertion and look for `Keep responses brief` separately
from the profile text. Inspect `root` before fixture cleanup for absence of
`memory-config.json`, `memory.json`, `memory.json.capture` and a Git checkout.
After cutover, repeat with Git absent from the child process search path
and a saved Detailed choice. Assert the first response uses Detailed and
the same files remain absent.

### Proposed removal after settings cutover

Before [#1173](https://github.com/ryumiel/kiki/issues/1173) retires these
consumers, require the [two-client cutover test](../specs/shared-rio-conversation.md#verify-a-change-during-speech)
on the implemented shared path without Git. Require separate OpenAI and
Grok model-input captures at the initial response and tool continuation.
Check both adapters across handoff, Restore and a Rio process restart,
plus isolation from a second Rio. Local settings round trips alone cannot
qualify removal.
Obtain approval before changing interfaces, contracts or validation
pipelines, or deleting existing files.

| Surface | Retirement and retained coverage |
| --- | --- |
| Desktop | Disconnect `KIKI_MEMORY_CONFIG`, the [reader](../../crates/kiki-desktop/src/client_preference_memory.rs), refresh worker and admission recorder. Replace Git snapshot tests with shared Rio admission tests. Keep General authoring, handoff, prompt and activity tests. |
| Desktop App and workspace | Drop `kiki-memory` from Desktop, Desktop App and CLI manifests and both workspace member lists. Retire the crate and its queue tests, then regenerate the lockfile. |
| CLI | Remove [memory dispatch](../../crates/kiki-cli/src/main.rs) and the [command family](../../crates/kiki-cli/src/memory.rs), including `--config`, `submit --detail`, observation, publication, retry and transfer operations. Retain unrelated commands. |
| Rio | Retire the [startup](../../kiki-rio/cmd/kiki-rio/main.go) check for `KIKI_RIO_MEMORY_CONFIG` and the `kiki-rio memory` migration hint. Replace the two memory rejection cases with startup coverage for an ignored stale variable. Keep protected provider dispatch and unrelated launcher rejections. |
| Integration tests | Replace the Windows `TestNativePreferenceMemoryThroughRealtimeTool` fixture and `KIKI_FIXTURE_PREFERENCE_MEMORY_CONFIG` with saved-settings coverage. Keep native General and base definition tests. Retire Go `internal/externalmemory`, its `KIKI_NATIVE_MEMORY_CLI` transfer test and the [MemoryPolicy adapter](../../kiki-rio/internal/riocomposition/external_memory.go) used by the [legacy voice test](../../kiki-rio/internal/voice/external_memory_test.go). Keep the independent [reconciliation fixture](../../scripts/external-memory-reconciliation.test.mjs) as decision evidence. |
| Contracts and operations | Review the transfer schema, fixture, [contract index](../../contracts/README.md) and [validator](../../scripts/contracts/validate-contracts.js) as one removal. Update this runbook, its [index](README.md), [setup](../getting-started.md), [Rio guidance](../../kiki-rio/README.md), [runtime boundary](../arch/rio-boundary.md#external-markdown-memory) and [navigation](../../MAP.md) together. Preserve the [decision history](../adr/external-markdown-memory-authority.md). |

Leave existing repositories, Markdown, configuration, keys, captures, queues
and transfer bundles untouched. Do not read them to seed settings, migrate
them or delete them automatically. Session-private tasks and
[manual feedback](../specs/feedback.md) retain their own storage and tests.
