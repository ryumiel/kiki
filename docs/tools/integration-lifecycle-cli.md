# Integration lifecycle CLI

Windows `kiki-integration.exe` can control the existing Integration for the local
application identity selected by its normal path resolution, including
`KIKI_DATA_DIR`. Commands never start Integration, initialize/repair identity,
select another instance, or acquire devices. Use matched Integration/Frontend
administration v5 builds; update and restart both together.

## Invocation

| Command | Successful result |
|---|---|
| `kiki-integration --show` | Show and focus the existing settings window |
| `kiki-integration --hide` | Hide that window and retire temporary settings work; keep flight resources |
| `kiki-integration --quit` | Acknowledge admission to normal owned retirement |
| `kiki-integration --quit --wait` | Confirm normal successful exit of the exact authenticated process |
| `kiki-integration --status` | Print current runtime, presentation and retirement observations |
| `kiki-integration --status --json` | Print one JSON object and newline |

Select exactly one action. `--wait` is valid only with Quit; `--json` only with
Status. Repeated flags, multiple actions, unknown arguments and combinations with
identity-maintenance commands fail before command delivery. No-argument GUI launch
and the separate stopped identity-maintenance commands keep their existing behavior.
These lifecycle commands do not apply to Frontend, headless, macOS or iOS.

## Launch with protected Rio

On Windows and macOS, pair the Integration installation in Settings before
selecting a protected voice target. Quit any running Integration and launch its
product executable with the saved pairing's numeric address and port.

```sh
kiki-integration --protected-rio wss://192.168.1.20:7202/voice
```

The flag selects the voice target for that launch. Pairing alone keeps the
normal launch behavior. Integration authenticates with its saved credential
and pinned host identity, then uses that TLS connection for voice. A rejected
credential or changed pin stops automatic connection attempts. Use a fresh
pairing when the host has revoked this installation.

On Windows, see [protected local Rio controls](../ipc/rio-local-lifecycle.md#current-application-scope)
for the optional `--local-rio-profile` flag and the Start and Stop menu actions.

## Command output

The release executable retains its Windows GUI subsystem and allocates no console.
Scripts must create a child with inherited/redirected handles and explicitly wait;
some shells otherwise detach GUI executables. For example, in PowerShell:

```powershell
$process = Start-Process -FilePath .\kiki-integration.exe `
  -ArgumentList '--status', '--json' -Wait -PassThru `
  -RedirectStandardOutput status.json -RedirectStandardError status-error.txt
$process.ExitCode
```

Errors and diagnostics go only to stderr. Command errors do not open a GUI dialog.
Human success output uses stdout. Nonwaiting Quit says `Quit request accepted.`;
waiting success says `Integration retired and exited.` Admission alone is not
cleanup confirmation.

## JSON and observations

`format_version` is `1`. A successful no-instance query can produce:

```json
{"format_version":1,"running":false,"target_id":"selected-target","instance_id":null,"process_id":null,"runtime_instance_id":null,"runtime_state":null,"presentation_state":null,"retirement_state":null}
```

| Field | Meaning |
|---|---|
| `running` | An authenticated Integration answered; false requires confirmed no-instance evidence |
| `target_id` | Selected committed local target, independent of a process incarnation |
| `instance_id` | Authenticated administration incarnation, or null without an instance |
| `process_id` | Verified pipe-server PID, or null; scripts must not use it as a durable identity |
| `runtime_instance_id` | Available runtime incarnation, otherwise null |
| `runtime_state` | `not_started`, `starting`, `ready`, `failed`, or `stopped` |
| `presentation_state` | `initializing`, `visible`, `hidden`, or `unavailable` |
| `retirement_state` | `not_requested`, `retiring`, `incomplete`, `failed`, or `complete` |

Runtime `stopped` means its work admission has been closed; retirement separately
describes cleanup. Fields are independent observations, not an atomic global
resource inventory. Runtime readiness does not imply window visibility or cleanup
success. No credentials or private settings appear. Query errors return no success
JSON and must not be interpreted as `running:false`. During final administration
teardown, current retirement details can become unavailable while the native
window continues displaying incomplete/failed shutdown.

The [administration schema](../../contracts/integration-admin.schema.json) owns
wire fields; [APP-04](../specs/application-roles-and-lifecycle.md#app-04--independent-lifetime)
owns lifecycle guarantees.

## Exit codes and wait bounds

| Code | Meaning |
|---|---|
| `0` | Observed Show/Hide, admitted nonwaiting Quit, valid Status including not-running, or confirmed waiting success |
| `2` | Invalid invocation; no action sent |
| `3` | Confirmed no instance for Show/Hide/Quit |
| `4` | Identity/discovery/authentication/protocol/query/dispatch error or unknown acknowledgement |
| `5` | Five-second wait expired without confirmed successful exit |
| `6` | Observed nonzero process exit, exit without cleanup confirmation, or positively observed terminal failure |

The [profile](../../contracts/integration-admin-profile.json) bounds attachment at
5,000 ms and requests at 10,000 ms. Waiting then uses one 5,000 ms deadline starting
at accepted Quit acknowledgement; it does not reset the owner's original cleanup
deadline. Before sending waiting Quit, the CLI validates and retains this
authenticated instance's protected cleanup-event handle alongside the exact server
process handle. It requests attachment closure and observes without reconnect,
replay or replacement following. Success requires both the event signaled by the
existing confirmed-cleanup owner and exact-process zero exit. Framework or Windows
session-end zero exit without the signal fails. Normal event-loop return preserves
native nonzero and setup-failure outcomes. Lost acknowledgement remains unknown,
even if the process subsequently exits. Timeout/caller exit does not cancel owned
cleanup, force termination or stop externally owned Rio.

An incomplete or failed owner can remain alive after administration has retired;
the caller then reports bounded unconfirmed exit, not invented detailed failure.
The existing local trust boundary excludes malicious same-user processes and
compromised accounts. The signal confirms owned cleanup, not crash attribution or
executable attestation; it does not make this observer tamper-proof.

## Troubleshooting

- Invalid arguments: select one action and only its supported modifier.
- Identity/security error: inspect the selected protected data root and use the
  existing deliberate stopped-owner recovery procedure; commands never repair it.
- Version mismatch: update both applications together and restart them.
- Unavailable while retiring: check the existing native shutdown status. Missing
  endpoint plus held configuration custody is unavailable, not not-running.
- Wait timeout: owned cleanup continues. Do not kill the process or automatically
  retry Quit. Inspect native status and explicitly reconcile before another action.
- Empty captured output: use redirected handles and an explicit process wait as
  above; inspect stderr and the child exit code before parsing JSON.
