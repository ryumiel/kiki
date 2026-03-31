# Subscription Catalog Disconnected from Generic Loader

## Affected Modules

- `crates/kiki-api/src/subscriptions.rs`
- `crates/kiki-api/src/stream.rs`

## Impact

`SubscriptionManager::new()` creates an empty catalog, so per-client
DCS-BIOS delta subscriptions silently reject all control IDs as unknown.
The SSE delta subscription feature is non-functional until the catalog is
wired to the generic DCS-BIOS JSON loader.

## Why It Exists

The DCS-BIOS native telemetry rearchitecture (PR #56) removed the
`include_str!` embedding of the hand-maintained `dcs-bios-catalog.json`
that `SubscriptionManager` previously consumed. The file itself was
deleted, but the subscription system still retains its own internal
`CatalogControl` / `CatalogReadSpec` types, which differ from the new
`ControlDef` / `OutputDef` types in `json_loader`. The generic loader
now maps over 1,100 controls for F-14B from native DCS-BIOS JSON files
(F-14.json alone contains 1,091 controls plus CommonData, MetadataStart,
and NS430 modules), making the subscription system's separate type
hierarchy even more redundant. Bridging the two was deferred to keep
PR #56 focused on the core telemetry pipeline.

## Suggested Cleanup Direction

1. Add `SubscriptionManager::from_controls(&HashMap<String, ControlDef>)`
   that converts `ControlDef` entries into the internal `CatalogControl`
   format.
2. Wire `StreamBroadcaster::new()` to accept the generic control map and
   pass it to `SubscriptionManager::from_controls()`.
3. Delete the internal `CatalogFile` / `CatalogReadSpec` / `ControlDataType`
   types and use `ControlDef` / `OutputDef` directly if practical.

## Cleanup Trigger

When delta subscriptions are needed by any consumer (e.g., a panel UI
that subscribes to specific BIOS controls for real-time updates).

## Priority

Medium

## Related Docs

- [DCS-BIOS catalog and subscriptions](../arch/dcs-bios-catalog-and-subscriptions.md)
