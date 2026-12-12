# Tools

Bucket index for `docs/tools/`: operator guides for the command-line tools this repository ships — how to run one, what it changes, and how to recover ([AFDS §5.12](../guidelines/documentation-standard.md)). This file lists exactly the bucket's files, alphabetically by filename. The owning implementation notes live with the code under [crates/kiki-tools/](../../crates/kiki-tools/README.md).

| Document | What it covers |
|---|---|
| [dcs-backup-cli.md](dcs-backup-cli.md) | `dcs-backup`: versioned backup and restore of DCS World Lua scripts, with state detection and safety checks |
| [dcs-patcher-cli.md](dcs-patcher-cli.md) | `dcs-patcher`: runbook for the patcher CLI backed by `kiki-tools::patcher` |
| [f14-bios-profile-setup.md](f14-bios-profile-setup.md) | Reproduce the pinned F-14B exporter fixes and generated catalog, install and roll back |
| [feedback-publication.md](feedback-publication.md) | Verify feedback originals, publish a scoped Git proposal and observe the accepted page |
| [gauge-capture.md](gauge-capture.md) | Passive source-bound F-14B gauge observations and evidence manifests |
| [integration-flight-notes.md](integration-flight-notes.md) | Transfer retained flight notes between Rio and Integration, recover an interrupted transfer, and roll back |
| [integration-lifecycle-cli.md](integration-lifecycle-cli.md) | Windows Integration Show/Hide/Quit/Status, script output and bounded exact-process waiting |
| [kiki-cli-configuration.md](kiki-cli-configuration.md) | Inspect persisted settings and interpret defaults or unavailable values |
| [kiki-cli-jester-tuning.md](kiki-cli-jester-tuning.md) | Standalone ARC-182 preset and TACAN tuning: invocation, verification and recovery |
| [kiki-cli-memory.md](kiki-cli-memory.md) | Configure and operate typed preferences, transfer legacy state and roll back custody |
| [kiki-rio-sources.md](kiki-rio-sources.md) | Manage registrations, permissions and explicit Secondary file changes on the Rio host |
| [vaicom-live-test.md](vaicom-live-test.md) | `vaicom-live-test`: running the VAICOM runtime-backed CLI stack against live DCS World |
| [vosk-macos-setup.md](vosk-macos-setup.md) | Restore the pinned macOS Vosk native library |
