# Inspect persisted configuration with kiki-cli

Use `config list` to inspect all registered keys or `config get` to inspect
one key.

```bash
cargo run --bin kiki-cli -- config list
cargo run --bin kiki-cli -- config get audio.input-volume
```

You can run either command while Integration holds writer custody. The output
describes persisted settings, which may differ from the values currently in
use. Inspection leaves the files as found.

The CLI labels defaults only when both `config/settings.json` and its recovery
file are absent. Verify that `config get` returns the expected v3 value.
Corrupt, unsupported or unsafe settings and pending recovery block settings
edits and Core startup. `config list` reports the error and can still show
independently readable environment entries. Secret entries show presence only.

Support for v1, v2 and unversioned settings has ended. For v3 initialization
and repair, see
[settings implementation and recovery](../specs/application-roles-and-lifecycle.md#settings-implementation-and-recovery).

## Check the Core client destination

Before running `status` or another authenticated command, check that you trust
the configured Core address. Requests carrying the IPC token can now go to a
configured LAN address even when a script supplies only `--port`.

Check `CORE_BIND_ADDR` and `CORE_HTTP_PORT` in the process environment first,
then in the app-data `.env`. The defaults are `127.0.0.1` and `7201`. An invalid
configured port falls back to `7201`. Clients dial `127.0.0.1` for a wildcard
bind (`0.0.0.0`) and preserve specific loopback aliases and LAN IPv4 addresses.
Each [client option](../../crates/kiki-cli/src/main.rs) overrides only its own
value. To keep a script on loopback, use `kiki-cli --host 127.0.0.1 status`.

Run `kiki-cli doctor` to check `/health` at the configured address. It ignores
both client overrides. If `doctor` reports a running Core but `status` fails,
check the script's overrides against the listener. Correct the configuration
or point the client at the trusted listener explicitly.
