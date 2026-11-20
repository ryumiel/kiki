# Integration lifecycle CLI

Windows `kiki-integration.exe` can control the existing Integration for the local
application identity selected by its normal path resolution, including
`KIKI_DATA_DIR`. Commands never start Integration, initialize/repair identity,
select another instance, or acquire devices. Use matched Integration/Frontend
administration v3 builds; update and restart both together.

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
| `6` | Observed nonzero process exit or positively observed terminal failure |

The [profile](../../contracts/integration-admin-profile.json) bounds attachment at
5,000 ms and requests at 10,000 ms. Waiting then uses one 5,000 ms deadline starting
at accepted Quit acknowledgement; it does not reset the owner's original cleanup
deadline. The CLI releases its administration attachment and observes the retained
exact server process handle, without reconnect, replay or replacement following.
The primary guards every framework exit request with a nonzero provisional code
until owned cleanup is confirmed. If the framework cannot post its initial exit
event and terminates directly, that fallback therefore cannot report success.
The existing cleanup owner converts an ordinary Quit to zero after retirement;
normal event-loop return additionally requires a zero native result and successful
setup. A nonzero crash/failure exit fails. Lost acknowledgement remains unknown,
even if the process subsequently exits. Timeout/caller exit does not cancel owned
cleanup, force termination or stop externally owned Rio.

An incomplete or failed owner can remain alive after administration has retired;
the caller then reports bounded unconfirmed exit, not invented detailed failure.
The existing local trust boundary excludes malicious same-user processes and
compromised accounts. An arbitrary externally forced zero-code termination cannot
be distinguished from normal zero exit; this observer is not tamper-proof crash
attribution.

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
