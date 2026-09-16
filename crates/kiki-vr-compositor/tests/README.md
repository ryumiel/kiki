# vr-compositor Tests

## How to run

```powershell
# All tests (unit + integration)
cargo test -p kiki-vr-compositor

# Integration tests only
cargo test -p kiki-vr-compositor --test integration
```

## What is covered

- Protocol layout checks (sizes, alignments, offsets) for `#[repr(C)]` structs
- Frame publication and consumer acquire semantics (producer/consumer correctness)
- Layout math (cylindrical placements)
- Shared memory producer/consumer round-trips
