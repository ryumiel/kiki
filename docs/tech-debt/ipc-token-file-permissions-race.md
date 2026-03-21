# IPC Token File Permissions Race

## Status

Accepted debt

## Affected Modules

- `crates/kiki-core/src/ipc_token.rs`

## Impact

On Unix, `write_token_file()` creates the file with default umask permissions
(typically 0644) and then calls `set_permissions(0o600)`. This leaves a brief
window where the file is world-readable. Any local process that reads the file
during this window can obtain the IPC auth token.

On Windows, the file relies on NTFS user-isolation and has no explicit ACL
restriction.

The practical risk is low: the token file lives in a user-owned data directory,
the window is sub-millisecond, and the threat model is defense-in-depth on a
single machine (not adversarial local users).

## Why It Exists

Rust's `std::fs::write` does not accept permission flags at creation time.
Atomic restricted-permission file creation requires platform-specific APIs
(`open(2)` with `O_CREAT | O_WRONLY` and mode `0o600` on Unix, or explicit
DACL on Windows via `CreateFileW`). This complexity was not justified for the
initial implementation given the threat model.

## Suggested Cleanup Direction

Replace `std::fs::write` + `set_permissions` with a helper that:

1. On Unix: uses `std::os::unix::fs::OpenOptionsExt` with `.mode(0o600)` to
   create the file with restricted permissions atomically.
2. On Windows: uses `std::os::windows::fs::OpenOptionsExt` with explicit
   security attributes if stricter ACLs are needed.

Example (Unix):
```rust
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;

let mut file = OpenOptions::new()
    .write(true)
    .create(true)
    .truncate(true)
    .mode(0o600)
    .open(&path)?;
file.write_all(token.as_bytes())?;
```

## Cleanup Trigger

When the project adds support for non-loopback deployments where local
filesystem security matters (e.g., multi-user servers), or when a security
audit flags this gap.

## Priority

Low

## Related Docs

- [ADR-011: IPC Auth Token](../adr/adr-011-ipc-auth-token.md)
- [Operational Infrastructure Maturity](../roadmap/operational-infrastructure-maturity.md)
