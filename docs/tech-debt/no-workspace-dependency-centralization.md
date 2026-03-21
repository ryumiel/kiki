# No Workspace Dependency Centralization

## Status

Resolved

## Affected Modules

- Root `Cargo.toml`
- All 11 crate `Cargo.toml` files

## Impact

Each crate specifies its own dependency versions independently (e.g., `tokio = { version = "1", ... }` appears separately in `kiki-runtime`, `kiki-speech`, `kiki-dcs`, etc.). This allows version drift between crates — one crate could pin `serde = "1.0.200"` while another uses `serde = "1"`. Cargo's resolver unifies to a single version in the lockfile, but the intent is not explicit and upgrades require touching every crate manifest individually.

## Why It Exists

The workspace was set up early with only `members` and `resolver = "2"` in the root `Cargo.toml`. The `[workspace.dependencies]` feature (stabilized in Rust 1.64) was not adopted at project inception and has not been retrofitted.

## Suggested Cleanup Direction

Add `[workspace.dependencies]` to root `Cargo.toml` for all shared dependencies:

```toml
[workspace.dependencies]
serde = { version = "1", features = ["derive"] }
serde_json = "1"
tokio = { version = "1", features = ["full"] }
thiserror = "2"
log = "0.4"
parking_lot = "0.12"
```

Then update each crate to reference workspace versions:

```toml
[dependencies]
serde = { workspace = true }
tokio = { workspace = true }
```

This can be done incrementally — one dependency at a time or one crate at a time.

## Cleanup Trigger

Next dependency version bump, or when adding a new workspace crate. Also a good candidate for a low-risk cleanup PR during a quiet period.

## Priority

Low (resolved)

## Resolution

Resolved by centralizing 17 shared dependencies into `[workspace.dependencies]`
in the root `Cargo.toml`. All 11 crate manifests now use `{ workspace = true }`
references. thiserror was unified from mixed v1/v2 to v2 workspace-wide.

## Related Docs

- [Cargo workspace.dependencies documentation](https://doc.rust-lang.org/cargo/reference/workspaces.html#the-dependencies-table)
