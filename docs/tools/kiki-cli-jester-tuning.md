# Jester channel-tuning CLI

## Trigger

Use these standalone commands to troubleshoot ARC-182 preset or TACAN channel
selection through VAICOM. Normal voice requests use the Core runtime path
described in [Core–Rio IPC](../ipc/core-rio.md#jester-tuning-parameters).

## Preconditions

- Complete the [local setup](../getting-started.md) for Rust tools.
- Before sending, run the patched DCS receiver with an F-14 mission and confirm
  the intended aircraft. These commands send directly to VAICOM and do not
  use Core's runtime ICS, phase or freshness gates.
- Record the current radio preset or TACAN channel, band and mode if restoration
  may be needed. Sending a valid command can change those selections.

The [Clap definitions](../../crates/kiki-tools/src/cli/vaicom.rs) and command help
own available flags, defaults and input constraints. The [behavior spec](../specs/comms-intents/flight-ground-jester-jtac.md#jester-channel-tuning)
owns supported tuning behavior; the [integration note](../knowledge/jester-rio.md#4-radio-channel-tuning-via-set-commands-arc-182-and-tacan)
explains the external encoding.

## Steps

1. Inspect the current help without sending:

   ```powershell
   cargo run --bin kiki-cli -- vaicom jester tune-radio --help
   cargo run --bin kiki-cli -- vaicom jester tune-tacan --help
   ```

2. Select an existing ARC-182 preset, for example preset 5:

   ```powershell
   cargo run --bin kiki-cli -- vaicom jester tune-radio 5
   ```

3. Select TACAN channel, band and mode intentionally. For example, select
   8Y in A/A mode:

   ```powershell
   cargo run --bin kiki-cli -- vaicom jester tune-tacan 8 --mode A --band Y
   ```

   The existing A/A alias remains available:

   ```powershell
   cargo run --bin kiki-cli -- vaicom jester tune-tacan 8 --aa --band Y
   ```

   Check help before relying on omitted options. Voice requests have explicit
   parameter requirements separate from these CLI defaults.

## Verification

An invalid request returns an error before transport creation or sending.
A successful command reports a sent request; this does not acknowledge DCS
acceptance or prove the cockpit changed. When testing live, inspect the actual
radio/TACAN selections before deciding that the operation succeeded.

For offline regression checks, use the shared encoder and production UDP tests:

```powershell
cargo test --locked -p kiki-dcs --no-default-features vaicom::jester::tuning
cargo test --locked -p kiki-runtime --no-default-features jester_proxy_controls_reach_udp_with_catalog_values
```

Offline verification follows [CONTRIBUTING.md](../../CONTRIBUTING.md#communication-command-verification);
live acceptance is not a required merge claim.

## Recovery

If validation fails, correct the arguments using help and retry. If the command
reports a transport error or the cockpit has not changed, check receiver
installation and connectivity using the [VAICOM guide](vaicom-live-test.md)
before sending again. A successful send without visible confirmation may already
have applied; inspect the cockpit before retrying.

Restore the recorded selections with validated tuning commands or cockpit
controls. The CLI has no automatic undo or simulator-state acknowledgment.
