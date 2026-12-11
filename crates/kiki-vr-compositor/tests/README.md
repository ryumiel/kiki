# vr-compositor Tests

## How to run

```powershell
# All tests (unit + integration)
cargo test -p kiki-vr-compositor

# Integration tests only
cargo test -p kiki-vr-compositor --test integration
```

## Fixtures and env vars

Run the [shared memory round-trip](integration.rs) on Windows. The test
creates its own mapping using the process ID and a counter. No external
producer or configured mapping name is needed. On other platforms a
placeholder replaces that round-trip. The portable widget tests still run,
so a passing suite there does not verify Windows IPC.

## What is covered

- Protocol layout checks (sizes, alignments, offsets) for `#[repr(C)]` structs
- Frame publication and consumer acquire semantics (producer/consumer correctness)
- Layout math (cylindrical placements)
- Shared memory producer/consumer round-trips
