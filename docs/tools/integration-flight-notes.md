# Transfer retained flight notes

Protected Integration owns flight notes after it negotiates
`core-relay-records/2` with Rio. Use this procedure for the same machine or for
separate Rio and Integration hosts. The commands run without voice, a model
provider, or Core. Keep both processes stopped during transfer.

The legacy profile defaults to the Rio host's OS configuration directory
under `Kiki/Rio`. Integration uses `integration-flight-notes` inside the
app configuration directory. Use the [transfer-aware pre-cutover Rio](https://github.com/ryumiel/kiki/commit/4debf322a630b64470edecea7e8310a3c218f05a) for legacy export and rollback. Build its `./cmd/kiki-rio` from that revision in a separate checkout. The current Rio CLI directs operators to this procedure. With a custom legacy directory, use
`--dir` on each Rio command. The Integration command accepts `--dir`
before the subcommand for inspecting synthetic or separately managed stores.
Use the default Integration path when transferring data into the running
Integration product.

## Transfer from Rio to Integration

1. Stop the processes that can write the profile. Preserve an offline copy
   of the original `flight-notes.db` if it exists. Keep that copy offline.
2. On the Integration host, run `kiki-cli flight-notes provision` and keep the
   destination ID it prints. The destination starts with writes disabled.
3. On the Rio host, run
   `kiki-rio flight-notes export --target <destination-id> --file notes.json`.
   The exporter durably retires the Rio writer with its versioned snapshot.
   The original notes remain readable in the legacy database. A profile with
   no saved notes still requires this transfer.
4. Copy `notes.json` to the Integration host when the paths are on different
   machines. The transfer holds unencrypted note text and flight observations.
   Use the same access controls you use for the original profile.
5. Run `kiki-cli flight-notes import notes.json` on the destination. It verifies
   the address, version, digest, record identifiers and sortie order, then
   stages the history with writes disabled.
6. Run `kiki-cli flight-notes inspect`. Compare the receipt with the transfer's
   `sha256`, check the record and sortie counts, and confirm the representative
   notes from the two most recently saved sorties. Check that
   `pending` is true and `writer_active` is false.
7. Run `kiki-cli flight-notes activate <sha256>` using that receipt. Resume
   Integration after activation succeeds.

An interrupted export leaves the source fenced once its retirement is
committed. Re-run the export with the same destination ID and an unused file
path. An incomplete or changed file fails before import applies any records.
Importing the identical transfer again returns its receipt. A different
record with an existing ID within the same sortie, or a conflicting sortie
order, aborts the entire transfer.

## Roll back to the legacy profile

1. Stop the Integration writer. Keep the original legacy profile stopped.
2. Run `kiki-cli flight-notes export-rollback notes-back.json`. The command
   retires Integration and exports the full history to the original Rio
   profile, including records written since migration. To retry an interrupted
   output, use a new file path.
3. Transfer the file to the Rio host and run
   `kiki-rio flight-notes import-rollback --file notes-back.json` against the
   original legacy profile. This transaction checks the source, destination,
   epoch and retained history, then stages the records with writes disabled.
4. Run `kiki-rio flight-notes inspect` against the same profile. Compare the
   SHA-256 receipt and note counts with the reverse transfer and confirm the
   representative current and previous results.
5. Run `kiki-rio flight-notes activate-rollback --sha256 <sha256>`. Resume
   legacy writers after activation succeeds.

Use a transfer-aware Rio build for the handoff and rollback. Older binaries
predate the retirement marker. Keep original backups offline and keep one
copy of each provisioned Integration profile. Copy transfer files between
hosts without copying writable profile directories.

The portable size budget accounts for escaping in both encodings. A legacy
history above the budget fails export before retirement. Managed writers
reject additions that would prevent a later transfer.

The file's digest detects damaged content. Custody relies on the operator
using the intended hosts, stopped writers and original profiles. The
[portable schema](../../contracts/flight-note-transfer-v1.schema.json)
defines the versioned bytes.
