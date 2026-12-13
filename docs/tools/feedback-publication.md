# Publish a feedback page from an original

For the shared Outbox, select the intended Rio, open the record by
ID and copy its original manually. Stop here for a personal handoff. No app
sends it onward. For an authorized Git proposal, save the complete text as
UTF-8 without BOM, preserving LF and the final newline. Reopen the
same ID on that Rio and compare the displayed SHA-256, computed before
copying, with the saved file’s SHA-256. Stop if the clipboard or editor
changed the text. Use this file
and digest in place of the local path and receipt below. Never give an
external tool access to the Rio store.

## External publication procedure

Use this procedure as an external editor and authorized publisher. Kiki only
[captures the original](../specs/feedback.md) and observes a selected page.
Use a trusted, full local checkout with Git 2.45 or later.
The examples use Bash with `sha256sum` (on macOS, use `shasum -a 256`). No account or
remote is required.

## Prepare one proposal

1. For [older desktop files](../getting-started.md#locate-offline-feedback), use the original directly. Record the approved
   repository, accepted branch, full starting commit, intake prefix and page.
   Confirm publication authority separately. Keep typed preference files out
   of scope. Handle the file as untrusted user text.
2. Require a clean index and working tree. In the same checkout the Inspector
   will read, use a separate proposal branch at the starting commit. Coordinate
   exclusive branch use through publication. Stop if any worktree has the
   accepted branch checked out or reserved, including for a rebase. Require
   an existing direct branch. Stop if it is symbolic or if another writer
   could change its type or checkout status during publication.
3. Verify the local file’s SHA-256 against the receipt. Look up the record ID
   in accepted intake. Reuse an identical original. Stop on a different digest
   for the same ID. For a new ID, copy unchanged bytes to an unused path such
   as `inbox/<id>.md`. Never replace an existing original.
4. Write interpretation separately. For example, in `projects/kiki/feedback.md`
   add `Reported [<id>](../../inbox/<id>.md)` and describe the evidence.
   Link independent verification before describing a fix as verified.
   Keep the selected page within 12,000 UTF-8 bytes or split it.
5. Stage only the approved paths. Record the candidate ID, starting commit,
   changed paths, proposed byte digests and source ID/digest in the same
   commit. A candidate identifies this exact proposal. Reconsidering the
   same record on another base or changing the proposed bytes requires a
   new candidate ID.

## Verify and publish

Run every command at the root of the approved checkout. In Bash set `base` to the approved full commit,
`proposal` to the reviewed commit, and `intake` to the literal relative
intake path. Here the accepted branch is named `accepted`. Run each check
separately and stop on error or mismatch.

```sh
set -o pipefail
inspect_git() {
  git --no-replace-objects --no-lazy-fetch --literal-pathspecs "$@"
}
inspect_git worktree list --porcelain
inspect_git for-each-ref --format='%(refname) %(objectname) %(symref)' refs/heads/accepted
inspect_git rev-list --parents -n 1 "$proposal"
inspect_git diff --no-relative --ignore-submodules=none --no-renames --name-status "$base" "$proposal"
inspect_git log -1 --format=%B "$proposal"
inspect_git ls-tree "$proposal" -- "$intake" projects/kiki/feedback.md
inspect_git cat-file blob "$proposal:$intake" | sha256sum
inspect_git cat-file blob "$proposal:projects/kiki/feedback.md" | sha256sum
```

Require exactly the direct `refs/heads/accepted` row at `$base` with an empty
symbolic target. Require a single parent equal to the approved base, regular blobs, the exact
scope and matching candidate evidence. Compare the actual intake digest to
the original and the page digest to the proposal. Attributes or filters can
change staged bytes. Never approve from working copies alone. Use a binary-safe
pipeline and check both commands’ exit statuses.

With the accepted branch still unheld, the publisher alone runs the conditional
update. Stop if it fails.

```sh
inspect_git update-ref --no-deref refs/heads/accepted "$proposal" "$base"
```

Resolve the accepted ref again. Confirm the reviewed commit and recheck the
accepted intake blob against the original.

```sh
observed=$(inspect_git rev-parse --verify refs/heads/accepted)
test "$observed" = "$proposal"
inspect_git cat-file blob "$observed:$intake" | sha256sum
```

If the head moved, preserve the intervening edit and reconsider the proposal
from the new revision. For a lost acknowledgement or uncertain remote push,
reconcile the original commit and candidate binding against accepted history
before retrying. Never force an update or invent a new ID to bypass uncertainty.

## Observe the page

In a connected Frontend conversation, [grant the selected page](../getting-started.md#private-markdown-summaries)
in that same checkout and refresh. Match commit and blob to the accepted page.
Summarize only on explicit request. A cancellation acknowledgement does not
guarantee that a claimed executor has stopped or its slot is immediately free.

Run the isolated example on Windows or macOS from the Kiki repository with
desktop build prerequisites. It creates a disposable local checkout and uses
a synthetic private result without contacting a provider. Run this required
feedback qualification separately from the ordinary suite so contributors
without the Inspector Git capability can still run desktop unit tests.

```sh
cargo test --locked -p kiki-desktop --bin kiki-desktop feedback_git_publication_and_private_projection -- --ignored
```
