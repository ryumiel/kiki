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
