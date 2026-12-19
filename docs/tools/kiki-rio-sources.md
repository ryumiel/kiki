# Manage Rio sources

Use the [Rio host command](../../kiki-rio/internal/sources/manage.go)
to maintain your reference collection without starting an Activity.

## Registration policy and current CLI

Only register repositories in a local environment you control. Rio relies on
Git for object integrity and cannot protect the checkout from malicious
changes by programs running as your OS user. See the
[operator trust boundary](../specs/rio-memory-sources.md#operator-trust-boundary).

Choose a checkout and local branch for each source. Checkouts can share
Git objects through hard links or alternates. Review the entire branch
history before authorizing outbound transfer. A search restriction cannot
limit what Git sends. Allow inbound updates separately from document writes. See the
[Git policy and rollout](../specs/rio-memory-sources.md#implementation-checklist).

Both roles require the root of a Git checkout and a short local branch
name. Rio rejects plain directories, subfolders and any `prefix` field.
Replace old registrations manually before starting Rio. Check the entire
repository before granting access. A nested repository qualifies only
at its own root.

Rio recovers local changes and verifies local commits before serving.
It checks remote branch tips once in the background. All active sources
share five seconds. You can talk or start a lesson while the check runs.
A different tip can indicate an update, a local lead or diverged history.
Only an explicit sync can bring in remote changes, including on a read-only
source. A lesson keeps its current version until the next lesson while
its materials remain accessible. Reloading the same registration, switching
Activities and reconnecting preserve the selected commit and make no new
remote request.

A read-only Memory grant restricts document edits. Git still needs to
create a temporary transfer directory in the checkout’s common Git
directory. If it cannot, the remote stays unverified and Rio continues
using valid local documents.

In desktop settings choose **Local Rio Memory → Show startup results**.
The report identifies the local process at the time of the request.
**Remote unverified · using local** means the first lookup can still use
the verified local commit. **Unavailable** means Rio excluded that source.
**No local documents** identifies a valid Primary before its first commit.
The report shows whether the remote branch exists without importing it.
**Remote check timed out** means Rio kept the startup revision but could
not confirm that the checkout was still available. Each lookup checks
access again and skips inaccessible sources.
Check its root and branch before retrying. A local lead or divergence
requires an explicit decision before publishing or reconciling changes.
Viewing the report never runs Git or plays an announcement or tone.

Use [Activity Instructions](../../kiki-rio/README.md#activity-instructions)
to identify a document with `sources instruction-target` and authorize it
for a model role.

## Before you start

Set `KIKI_RIO_MEMORY_SOURCES` to the same private JSON file used by Rio.
See [registry setup](../../kiki-rio/README.md#read-only-markdown-sources).
Use an independent Git checkout. Keep the registry
outside those roots. Use one configuration path and avoid concurrent manual
edits. Back up any files you intend to change.

Use the main working directory or an independent clone for Git sources.
Rio rejects linked worktrees created by `git worktree add`, including
paths inside them. Rio reports existing entries as inactive
on validation. Remove the entry and register a supported root to restore
access. This leaves the working files intact. Other worktrees elsewhere
do not affect the main checkout.

## Register a source

Replace the example root and branch with yours. In Windows PowerShell 5.1,
use the stop-parsing token and escaped quotes on one line.

```powershell
kiki-rio --% sources add "{\"id\":\"notes\",\"kind\":\"git\",\"branch\":\"main\",\"root\":\"D:/Reference/Notes\"}"
```

In a POSIX shell, pass the JSON in single quotes.

```sh
kiki-rio sources add '{"id":"notes","kind":"git","branch":"main","root":"/srv/notes"}'
```

Use a unique ID. If the root shares material with another registration,
Add warns once and registers the source without asking for confirmation.
Check both IDs with `sources list`. Each has its own permissions. Disabling
one leaves the other available under its existing scope. To stop all access
to shared material, review each registration that can reach it.

Inspect the registration, disable it, grant write permission and enable it
again. Changing permission alone leaves the disabled flag in place.
The default permission is `read_only`.

```sh
kiki-rio sources list
kiki-rio sources disable notes
kiki-rio sources permission notes read_write
kiki-rio sources enable notes
kiki-rio sources list
```

## Change a Secondary file

Only use these examples for an enabled, writable Secondary without an
Activity restriction. See [source access](../specs/rio-memory-sources.md#source-management).
Choose a Markdown path under the registered root with an existing parent
directory. Supply complete UTF-8 content within the scan budget.

Copy REV from the latest list output's `revision` field. Before each edit or
delete, inspect the working file and replace HASH with its current lowercase
SHA-256 from `sha256sum` or `(Get-FileHash D:/Reference/Notes/entry.md).Hash.ToLowerInvariant()`.
These POSIX shell examples create a new file, replace its contents and
finally delete that file. Run only the operation you intend.

```sh
kiki-rio sources create notes REV entry.md new < draft.md
kiki-rio sources edit notes REV entry.md HASH < revised.md
kiki-rio sources delete notes REV entry.md HASH
```

Git changes stay in the working tree. Lookup reads the committed revision
until you commit the change and restart Rio. Rio uses the shared Git metadata directory
for a local lock during publication. A pending correction or withdrawal can
block edits to the affected target. Check the active registration and
checkout before retrying. To return to read-only use or unregister
the source, choose the relevant command below. Removing a registration
preserves files, working changes and Git history.

```sh
kiki-rio sources permission notes read_only
kiki-rio sources remove notes
```

## Verify

Run `kiki-rio sources list` and check the ID, root, disabled flag and
permission. Inspect any changed files directly. After the registry reloads,
restart voice if needed and start a fresh search in General. Disabled and
removed IDs should be absent from results. If you move a checkout, verify its configured path before
retrying. Register its new path if the old path is no longer valid.

## Recover

If a root goes offline, list the stored registrations and disable or remove
that ID. During a reload, Rio withholds inaccessible sources and reports
partial coverage for affected lookups. Other healthy sources remain usable.
[Startup](../specs/rio-memory-sources.md#process-startup) also isolates
unreadable checkouts. Restore the mount and run Enable to revalidate that source.

Rio refuses edits when it cannot preserve the original file access rules.
Use your local editor to preserve custom permissions. If a revision or hash
check fails, inspect both the registry and file before retrying. Restore
unwanted content changes from your backup. If a crash leaves an empty
`.lock` directory beside the registry, stop Rio and verify that no source command or Git writer is running
before removing that directory.
