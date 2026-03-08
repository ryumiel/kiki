# External References

This folder holds guidance about upstream or vendor documentation used during Kiki development.

These files are supporting references, not Kiki-owned truth. Kiki-authored integration guidance about DCS, DCS-BIOS, VAICOM, or similar external systems belongs in `docs/knowledge/` or module docs, while canonical architecture, decision, and spec content belongs in the owned buckets.

We do not ship copied DCS install API documents from local developer machines.

For DCS Lua work:

- Use [../knowledge/dcs-lua-api.md](../knowledge/dcs-lua-api.md) for the repo-owned synthesis.
- On a developer machine, inspect vendor API docs under `<DCS install>/API/`.
- On a developer machine, inspect vendor export comments under `<DCS install>/Scripts/Export.lua`.

## Related Docs

- [DCS Lua Script API Guide](../knowledge/dcs-lua-api.md)
- [Knowledge Hub](../knowledge/README.md)
- [VAICOM Adapter](../../crates/kiki-dcs/src/vaicom/README.md)
- [DCS-BIOS Adapter](../../crates/kiki-dcs/src/dcs_bios/README.md)
- [Documentation Standard](../guidelines/documentation-standard.md)
