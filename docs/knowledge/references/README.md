# Copied References

This folder is for copied upstream or vendor material (API references, protocol snapshots) about external systems Kiki integrates with. Everything here is copied, not Kiki-authored, and it is never canonical for repository behavior ([AFDS §5.11A](../../guidelines/documentation-standard.md)). Kiki-authored knowledge about the same systems lives one level up in [docs/knowledge/](../README.md); canonical architecture, decision, and spec content lives in the owned buckets.

We do not ship copied DCS install API documents from local developer machines.

For DCS Lua work:

- Use [../dcs-lua-api.md](../dcs-lua-api.md) for the Kiki-owned synthesis.
- On a developer machine, inspect vendor API docs under `<DCS install>/API/`.
- On a developer machine, inspect vendor export comments under `<DCS install>/Scripts/Export.lua`.

## Related Docs

- [DCS Lua Script API Guide](../dcs-lua-api.md)
- [Knowledge Hub](../README.md)
- [VAICOM Adapter](../../../crates/kiki-dcs/src/vaicom/README.md)
- [DCS-BIOS Adapter](../../../crates/kiki-dcs/src/dcs_bios/README.md)
- [Documentation Standard](../../guidelines/documentation-standard.md)
