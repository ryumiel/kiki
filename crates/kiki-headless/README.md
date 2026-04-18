# kiki-headless

## Purpose

`kiki-headless` is the minimal binary wrapper around `kiki-runtime` for running
Kiki without the desktop shell. It initializes logging, builds
`RuntimeWiring`, starts the shared services, and keeps the process alive until
shutdown.

## Public Entry Point

- `src/main.rs` — headless process startup, runtime wiring, and Ctrl+C-driven
  shutdown.

## Error Boundary

- Interior runtime setup stays typed in `kiki-runtime`.
- `main()` returns `anyhow::Result<()>` at the process boundary because
  the headless binary only needs to log or print startup failure and exit
  cleanly. See [error-handling.md §3](../../docs/guidelines/error-handling.md).

## Quickstart

```powershell
cargo run -p kiki-headless
```

## Related Docs

- [../kiki-runtime/README.md](../kiki-runtime/README.md)
- [../../docs/adr/adr-005-headless-core-mode.md](../../docs/adr/adr-005-headless-core-mode.md)
