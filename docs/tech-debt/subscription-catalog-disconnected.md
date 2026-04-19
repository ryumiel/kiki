# Subscription Catalog Disconnected from Generic Loader

**Status:** Resolved

Resolved by reconnecting the subscription catalog to the generic DCS-BIOS
JSON loader. The internal `CatalogControl` / `CatalogReadSpec` /
`ControlDataType` types were deleted and replaced with `ControlDef` /
`OutputDef` from the generic loader. See PR for #75.
