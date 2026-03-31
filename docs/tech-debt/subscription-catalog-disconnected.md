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

The DCS-BIOS native telemetry rearchitecture (PR #56) deleted the
hand-maintained `dcs-bios-catalog.json` that `SubscriptionManager`
previously loaded via `include_str!`. The subscription system retains
its own internal `CatalogControl` / `CatalogReadSpec` types, which
differ from the new `ControlDef` / `OutputDef` types in `json_loader`.
Bridging the two was deferred to keep the PR focused on the core
telemetry pipeline.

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
