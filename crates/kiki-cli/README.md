# kiki-cli

The Runtime-backed command line for status, recipients, intents, radio,
transcript, briefing, and monitoring also supports standalone diagnostics,
trace, replay, configuration, and external preference memory. Run `cargo run -p kiki-cli -- --help` for the
command list.

Without a subcommand, `kiki-cli` calls `kiki_runtime::runtime::run(network)`.
It resolves the network configuration once at the process boundary, as defined
in [ADR-016](../../docs/adr/network-configuration-resolution.md).

## Configuration CLI custody

`kiki-cli config set --offline <key> <value>` explicitly acquires exclusive
configuration-root ownership and uses the runtime owner without starting DCS.
It rejects a live owner, stale/invalid resource or failed persistence. A plain
`config set` requires the live Integration adapter; until that binding is present
it reports unavailable and never falls back to direct writes.

See the [CLI configuration guide](../../docs/tools/kiki-cli-configuration.md)
for persisted inspection and [configuration semantics](../../docs/specs/application-roles-and-lifecycle.md#app-02--one-configuration-authority)
for application/restart results and aircraft-format downgrade limits. The CLI
prints saved status separately from application/restart state.
`cargo test -p kiki-cli --test configuration_owner` exercises the actual CLI
process, exclusive offline admission and refusal to bypass a live owner.

## External preference memory

The standalone Memory command lists observed reply preferences, queues a
correction and explicitly reconciles one proposal against Git. Setup,
legacy state transfer and rollback are in the
[external preference memory runbook](../../docs/tools/kiki-cli-memory.md).

## Runtime features

Default CLI builds enable `scenario-yaml`, `audio-hardware`, `gamepad` and
`vosk-recognition`. The last three forward to the corresponding
`kiki-runtime` features. The runtime dependency disables its implicit defaults,
so selecting the CLI with `--no-default-features` also omits those hardware
capabilities unless another selected package enables them.

```bash
cargo build --locked -p kiki-cli --bin kiki-cli --no-default-features
cargo build --locked -p kiki-cli --bin kiki-cli --no-default-features --features kiki-cli/vosk-recognition
```

The first command builds the CLI without audio hardware, gamepad or Vosk; the
second enables Vosk alone. Default builds retain all three capabilities and
scenario YAML support. See the
[portable validation guide](../../docs/getting-started.md#portable-rust-feature-selection).

## Jester channel tuning

Operator preconditions, examples, verification and recovery live in the
[Jester tuning CLI runbook](../../docs/tools/kiki-cli-jester-tuning.md).
[Clap definitions](src/vaicom.rs) and command help own flags and defaults.

The CLI and Core runtime reuse the
[shared numeric encoder](../kiki-dcs/src/vaicom/jester/tuning.rs) and aircraft
catalog. Standalone CLI commands send directly to VAICOM; normal voice requests
retain Core eligibility and serial queue admission.

## Core tools

With Core already running, `kiki-cli tool list` prints the available tools,
argument schemas and current binding as JSON. Invoke one with, for example,

```text
kiki-cli tool call query_f14_display_status
kiki-cli tool call execute_checklist --args '{"intent":"CHK.STARTUP","action":"start"}'
```

Pass `--args` as a JSON object with the arguments listed by Core. The commands
use the IPC token from the environment or Core's token file, and honour the
global `--host` and `--port` options. The call fetches the current binding before
submitting the request. If the connection fails after submission, the CLI reports
an unknown outcome so the operator can inspect the state before taking action.
