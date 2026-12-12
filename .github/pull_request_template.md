## Summary

-
-

## Why

<!-- What problem does this solve, and why should it change now? -->

## Implementation Notes

<!-- Summarize by behavior, subsystem, or reviewer concern. Do not write a file-by-file changelog. -->

-
-

## Documentation Impact

<!-- Complete one path. -->

- [ ] Updated durable docs for this change.
- [ ] No doc/spec/contract update needed because:

<!-- Check every area that this PR touches, or leave unchecked when it does not apply. -->

- [ ] Architecture or module docs: `docs/arch/`, module `README.md`, or `architecture.md`
- [ ] Specs or roadmap: `docs/specs/`, `docs/roadmap/`
- [ ] Decision record created, updated, replaced, or deleted. Name each record and action here and first in Summary. For a combined PR, explain why the code, specification, contract, or architecture change directly requires it.
- [ ] Tech debt: `docs/tech-debt/`
- [ ] Shipped tool or CI workflow docs: `docs/tools/`, `docs/ci/`
- [ ] Rule change in `AGENTS.md`, `CONTRIBUTING.md`, or `docs/guidelines/` (this PR's subject; verification updated, see [AFDS §7.2](https://github.com/ryumiel/kiki/blob/main/docs/guidelines/documentation-standard.md#72-same-pr-update-rules))
- [ ] DCS-BIOS telemetry or external knowledge: `docs/knowledge/`
- [ ] Desktop, audio, or VR overlay docs: `desktop/README.md`, `docs/ipc/desktop-rio-audio.md`, `docs/ipc/vr-overlay-shmem.md`
- [ ] Repository navigation: `MAP.md` and the owning bucket index

## Contract Or IPC Impact

<!-- Complete one path. -->

- [ ] Updated authoritative schemas or fixtures in `contracts/`.
- [ ] Updated related IPC docs or examples in `docs/ipc/`.
- [ ] No contract or IPC update needed because:

<!-- Check every boundary that this PR touches, or leave unchecked when it does not apply. -->

- [ ] Core/Rio IPC
- [ ] Rio tool requests or intent dispatch
- [ ] DCS-BIOS telemetry ingestion
- [ ] Audio capture, recognition, or streaming
- [ ] Desktop Tauri commands or events
- [ ] VR overlay shared memory

## Verification

- [ ] Unit tests:
- [ ] Integration tests:
- [ ] Contract validation:
- [ ] Documentation validation:
- [ ] Manual checks:

## Risk Or Manual Checks

- Risk:
- Rollback or mitigation:
- Manual checks:

## Related Issues

Closes #
