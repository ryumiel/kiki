# Inspect persisted configuration with kiki-cli

Use `config list` to inspect all registered keys or `config get` to inspect
one key.

```bash
cargo run --bin kiki-cli -- config list
cargo run --bin kiki-cli -- config get audio.input-volume
```

You can run either command while Integration holds writer custody. The output
describes persisted settings, which may differ from the values currently in
use. Inspection of supported legacy settings leaves the files as found.

When the settings file is absent, the CLI labels the settings values as defaults.
When the file is corrupt, unsupported, or unsafe to read, settings are
unavailable. The list can still show independently readable environment
entries. Secret entries show presence only.

For repair and migration, see
[settings implementation and recovery](../specs/application-roles-and-lifecycle.md#settings-implementation-and-recovery).
