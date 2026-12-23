# Debugging and testing Kiki and Rio on Apple platforms

Choose the smallest setup that includes both ends of the behavior you want to observe. For example, to debug a disabled Start button on iPhone, inspect media readiness on the phone. To verify that Start succeeded, compare the app transition with the reply from the selected Rio host.

| Question | First check | What to observe |
| --- | --- | --- |
| Can the Rust Frontend exchange fixture audio with Go Rio? | On Apple Silicon, run `npm run test:v3-offline-local` and `npm run test:v3-offline-protected`. | Check PTT capture, completed digital playback, End and fresh Start on local and authenticated loopback connections. |
| Can the client start a General operation with Go Rio? | From `kiki-rio/`, run `go run ./cmd/kiki-rio --isolated -provider deterministic -listen 127.0.0.1:0`. Enter `ws://127.0.0.1:<reported-port>/voice` in the [Mac v4 client](../ipc/remote-client.md#run-v4-on-one-mac). | Same-connection hello, media readiness, Start and End. Check that a fresh Start succeeds. |
| Does macOS Integration accept local administration? | From the repository root, run `cargo test --locked -p kiki-api --test integration_admin_process`. For both actual apps, run the [Frontend and Integration lifecycle check](../getting-started.md#macos-frontend-and-integration-lifecycle). | The first suite launches a peer process. The lifecycle driver exercises product commands in two WebViews and checks what survives Quit. |
| Does the packaged app contain a working Go Rio? | Run `node scripts/macos-rio-sidecar-smoke.mjs "$APP"` with `APP` set to the built Kiki.app path. | The bundled executable has the expected architecture, reports its Go build version, opens its isolated listener and exits. |
| Does the iOS build link and does the UI respond? | Use the [Simulator build and install instructions](../ipc/remote-client.md#ios-build-install-and-run), then the [native XCUITest driver](../ipc/remote-client.md#native-xcuitest-driver). | Record compile/link, launch and the observed UI transitions separately. |
| Can a signed iPhone use the LAN, microphone and speaker? | Run the physical-device sequence below with the installed test build and the intended Rio implementation. | Record enrollment, Start, capture, playback and listening individually. |

For broader device-free checks use `npm run validate:macos-preparation`. For default-feature tests, including native recognition, follow [macOS native setup](../getting-started.md#macos-native-tests). Release and platform qualification have their own [activation and evidence procedure](../ci/pipeline-architecture.md#apple-qualification-workload).

## Identify the candidate and isolate the run

Use a dedicated checkout. Record the requested remote ref, compare its fetched SHA with `git rev-parse HEAD`, and record `git rev-parse 'HEAD^{tree}'`, the tested base, and `git status --short`. Identify each independently built peer, app and test runner. For a signed app, preserve the archive or IPA digest and its build-to-commit record. If only installed metadata is available, report the bundle ID, version and build and mark its source SHA unknown.

Record the OS, architecture and applicable Rust, Go, Node and Xcode versions. Before starting a fixture, identify the existing listeners and processes. Use an unused port, disposable data roots and a short test home. The full macOS activation socket path must fit in 103 UTF-8 bytes. A disposable `HOME` redirects some files. The login Keychain and distribution Rio management socket belong to the effective OS account. Check the socket owner, inode and listener before and after a run. Use an unlocked test login or explicitly scoped test entries, and preserve the shared device identity. For a shared phone, agree on the device window and which app, registrations and permissions may change.

If a configuration storage test reports `UnsafePath`, record which temporary root the test used. Retry the same test with `TMPDIR` set to a fresh private directory under the test user's home, then rerun the aggregate with that setting. Keep the original error and the retry result. Remove the temporary root after its consumers exit.

For a packaged launch failure, build with `npm --prefix desktop run bundle:macos -- --bundles app` and launch that bundle in the test login. If the GUI exits before rendering, capture the loader error, inspect the executable's linked libraries with `otool -L`, and check the signatures of the app and embedded libraries with `codesign`. A checkout-relative library or a Team ID mismatch can surface only at launch. For sidecar smoke-test controls, use disposable copies of the bundle with the sidecar missing or its execute permission removed, and verify the check fails for each copy.

## Mac process, pairing and reconnect checks

**Local administration.** Inspect the individual macOS test names and counts in the process suite. A successful current-version hello proceeds to subscription and state hydration. For an older well-formed reply, look for rejection before subscription and EOF at the peer. For wrong credentials, wrong targets or malformed input, inspect the fixture's side-effect checks. To exercise the local Integration path, choose **Select local Integration** in Settings and **Retry observation** in DCS observation. **Connect / Recover** in the conversation view selects Rio. For a managed Rio connection failure, distinguish a missing control socket, a stale socket with no listener and a live service returning an error. Inspect the owner before touching the path. [Managed IPC process proof](../ipc/integration-admin.md#common-adapter-and-reproducible-macos-proof)

**Pairing.** Check that the login account's managed service slot is free, then start a fresh test profile with a fixed loopback endpoint using the [protected deterministic Rio instructions](../../kiki-rio/README.md#protected-deterministic-rio) in the Mac login session. In each product's pairing UI, issue a separate invitation and pair that installation. Confirm that Frontend and Integration appear as distinct registrations even on the same Mac. Quit and reopen each app, then restart the same Rio profile and check saved-credential authentication. Before testing active revocation, use **Connect with saved pairing** on Frontend. Quit Integration and wait for its process to exit, then relaunch it with its paired `--protected-rio` endpoint. Confirm both clients have active connections to the same Rio. **Verify saved pairing** in Integration checks the stored credential. Revoke just one test registration. Observe whether its active connection retires, whether its next authentication fails, and whether the other installation's already-open connection survives. Record the surviving connection before reconnecting that app. A reconnect exercises saved credentials on a new connection. [Desktop pairing controls](../../desktop/README.md#standalone-and-remote-rio)

Exercise invitation replacement, reuse after one successful redemption, and expiry separately. Verify each rejected invitation leaves existing registrations intact. If the GUI reports a storage error before Rio lists a new installation, trace the first failing boundary in the actual app: profile path resolution, installation-marker creation and sync, or Keychain access. Capture the error status without recording credential values. If a host moved, retry the saved pin against its new address. For an identity-change control, use a different test host at the old address and observe rejection. For a CLI-only reproduction, run `go test -count=1 -v ./cmd/kiki-rio -run '^TestProtectedPairingThroughCLI$'` from `kiki-rio/` in a test login session with the managed service slot free.

### Isolated pairing credentials on macOS

Use the verification harness to exercise protected registration and saved
reconnect without a login Keychain session. The harness creates two
owner-only directories under `/private/tmp` and uses synthetic credentials.
Fresh client processes enroll and reconnect through Go and the Desktop
Frontend and Integration profiles. Selective revocation checks role and
installation separation. Both runs use the same fixture selectors, and
cleanup of the first run leaves the second usable. The harness checks bad
store paths and inspects the test binaries for login Keychain imports.

From the repository root, build the Desktop test executable after preparing
the native assets. [macOS native build setup](../getting-started.md#macos-native-tests)

```sh
desktop_test=$(
  cargo test --locked -p kiki-desktop --bin kiki-desktop --no-default-features \
    --no-run --message-format=json |
    jq -er 'select(.executable != null and .target.name == "kiki-desktop") | .executable'
)
(
  cd kiki-rio
  KIKI_RIO_VERIFY_DESKTOP_TEST="$desktop_test" CGO_ENABLED=1 \
    go test -mod=readonly -tags=rio_pairing_verification -count=1 -v \
    ./cmd/kiki-rio -run '^TestMacOSPairingVerification$'
)
```

For the combined check, use a checkout that also includes Rio's
`rio_control_verification` build tag. From the repository root, build a managed
fixture with both tags and its default symbol table and pass it to the same
test. The harness checks that Rio contains the compiled control backend and
that the launched process owns the private socket. Each run supplies its
private directory to both the credential store and the management endpoint.
The test issues codes and lists and revokes registrations through the private
socket, then stops Rio through that socket. [Management isolation issue](https://github.com/ryumiel/kiki/issues/960)

```sh
(
  staging=$(mktemp -d /private/tmp/kiki-pair-build.XXXXXX) || exit 1
  trap 'rm -rf "$staging"' EXIT
  cd kiki-rio
  CGO_ENABLED=1 go build -mod=readonly \
    -tags=rio_control_verification,rio_pairing_verification \
    -o "$staging/kiki-rio" ./cmd/kiki-rio &&
  KIKI_RIO_VERIFY_MANAGED_PRODUCT="$staging/kiki-rio" \
    KIKI_RIO_VERIFY_DESKTOP_TEST="$desktop_test" CGO_ENABLED=1 \
    go test -mod=readonly -tags=rio_pairing_verification -count=1 -v \
    ./cmd/kiki-rio -run '^TestMacOSPairingVerification$'
)
```

Record the worker and Rio build identities, the test result, and whether
the managed endpoint was included. Ordinary Go builds and Desktop app
binaries use the login Keychain. For UI and native credential-store proof,
follow the login-session pairing procedure above.

### Protected integration and operation recovery

**Protected Integration.** Launch the candidate Integration with `--protected-rio wss://<numeric-address>:<port>/voice` using its paired test profile. Match authentication, v4 hello and media readiness to one TLS connection. Disconnect the fixture peer, then look for all three on the new connection. When testing LAN controls, first observe refusal with LAN disabled. Enable the private test endpoint, pair from the other device, disable LAN during the connection, then re-enable it and retry with the saved credential. If credentials were seeded by a fixture, record enrollment through the Settings UI as untested. After revocation, check the next authentication result and observe whether further attempts cease during a stated interval. [Protected LAN controls](../ipc/rio-local-lifecycle.md#manage-protected-lan-access)

**Operation recovery.** Record which process owns Rio. App-owned recovery can reuse its child PID and Quit should retire it. Check an independently launched Rio by reconnecting after app exit. For a delayed Start with a deterministic fixture, record when the server answers and when the client stops waiting. After End during setup or delayed media, try a fresh Start on the same connection and check for late audio from the previous operation. Use the candidate's deadlines and identify any injected delay or synthetic PCM in the report.

### Isolated managed Rio sidecar on macOS

From `kiki-rio/`, run the managed sidecar check and the distribution endpoint
check with the Apple SDK:

```sh
CGO_ENABLED=1 go test -tags=rio_control_verification -count=1 -v ./cmd/kiki-rio -run '^TestDarwinVerificationControl$'
CGO_ENABLED=1 GOFLAGS=-tags=rio_control_verification go test -tags= -count=1 -v ./internal/lifecycle -run '^TestDarwinDistributionControlEndpoint$'
```

The first command builds the sidecar and runs two deterministic loopback
instances under the same login. It checks invalid directories, the startup and
lease locks, and `start`, `status`, and `stop` across separate processes. It
stops its own instances and removes its run directories after confirmed
retirement. If the test cannot confirm retirement, it reports the retained
fixture path for recovery. The second command checks the
distribution build's `~/Library/KikiRio/control.sock` selection with a disposable
account home. The macOS bundle clears Go build tags for its distribution sidecar.

To use the verification sidecar in another authorized fixture, build
`./cmd/kiki-rio` with `CGO_ENABLED=1 go build -tags=rio_control_verification`
and write the binary into the fixture's staging directory using `-o`. Create
each control directory with `mktemp -d /private/tmp/kiki-rio.XXXXXX`. Set
`KIKI_RIO_VERIFY_CONTROL_DIR` to that exact path for `start` and every
management command. The child inherits the setting. Use `-provider
deterministic -listen 127.0.0.1:0` for a loopback-only run. The private
directory must already exist and the complete socket path must fit in 103
bytes. Stop that instance, confirm its socket is gone, and remove the
directory created for the run.

Use `pair-code` with the same directory only in an approved protected fixture.
The deterministic loopback check exercises process isolation without
initializing protected pairing. Follow the protected pairing setup above
for credential custody and cleanup.

### Offline voice and process controls

- For a missed Start deadline, delay provider setup without sending End. Record the Go rejection and whether the Rust worker remains authenticated. In a second fixture run, withhold only that reply and record the client's own timeout. Check whether the late provider starts, whether any audio escapes, and whether an explicit fresh Start succeeds.
- For slow playback, hold a synthetic output write open, send End while the writer is blocked, then release it. Measure server handling and client acknowledgement separately. Compare the old and new operation IDs and generations, and check the old capture and playback counters after the next Start.
- Exercise Training with the Rust worker and Go Training service joined over loopback. Compare PTT input samples with the release count, then compare received PCM, samples drained by the synthetic device and the completion reported to Rio. Repeat a second turn after End on the same connection. Record any test-only adapter. Go-only and Rust-only suites exercise their respective peers independently.
- To check service lifetime, keep a simulated Core alive across End and Quit. Verify its control and state endpoints still respond. When General or Training should leave Core idle, count connections at dedicated Core endpoints. For DCS, vary the simulated Core readiness and record the observed change in admission. For device-free TX4 coverage, exercise re-press of the same input and exclusion of a different control. Observe retirement of the TLS writer and synthetic capture, and identify any Windows-only cases excluded on macOS.

## Signed iPhone on a test LAN

1. **Identify the installed app.** With the phone paired to Xcode and unlocked, select the physical device and set `DEVICE` and `BUNDLE_ID` to the intended identifiers. Check the app before launching it.

   ```sh
   xcrun devicectl list devices
   xcrun devicectl device info apps --device "$DEVICE" --bundle-id "$BUNDLE_ID"
   xcrun devicectl device process launch --device "$DEVICE" "$BUNDLE_ID"
   ```

2. **Choose the route.** Pair the Frontend with the protected Go host and reconnect with the saved credential. For DCS, select the intended Core. For Fallon, select Flight Training and explicitly request the first briefing. Record simulated input and digital playback separately from physical device observations. [Activity setup](../ipc/remote-client.md#dcs-and-fallon-on-a-paired-rio-host)

3. **Observe the phone.** Use the handset or, when available, its interactive screen in Xcode Device Hub (`com.apple.dt.Devices`). Select the physical iPhone. Outside the secure prompt, take a fresh screenshot after each tap and locate the next control on the current screen. The Mac window's accessibility tree can stay unchanged while the phone UI changes. If a pasted endpoint is mistyped, select the whole field, enter the scheme one key at a time, append the numeric address and verify the full text. For repeatable gestures, target the installed test app's bundle ID in the XCUITest runner and identify the runner build separately.

4. **Check the session.** For protected General, confirm authentication, choose **Enable audio** when offered and check media readiness. For legacy hosts confirm **DCS** or **Training** for Fallon. Wait for **Ready to start**. Tap **Start** once, then correlate **Session active** with the host's accepted Start on that connection (legacy `ok / operation_started`). For a Start/End-only run, tap **End** and correlate its reply. For a physical voice run, leave the operation active through the next step. If the phone shows `media_not_ready`, record the permission and audio route, the exact status and whether Start is enabled. Record later steps as unobserved if the run stops here.

5. **Check physical audio when it matters.** End remote screen interaction for acoustic checks. Hold PTT on the handset or with a runner bound to that app. Wait for this press's native `capture_started` before speaking or playing the stimulus. Silence the stimulus, release PTT, and correlate capture, reply PCM, playback completion and what the listener heard. For shared voice, listeners at both devices observe the same reply interval. Compare conversation identity and transcript order on both displays through handoff or reconnect. After the final turn, tap **End** and confirm the host reply. [Physical handoff and diagnosis](../ipc/remote-client.md#physical-iphone-and-windows-voice-handoff-protected-v4)

### Joint session and passive observation

Before a shared turn, have both operators confirm the same Rio instance and conversation, voice owner, audio routes and listening window. Keep the session open across transfers. If capture fails during Device Hub interaction, record the native audio error, end remote interaction and repeat locally or with the bound gesture runner. A known deterministic click can establish audible playback. Phrase recognition requires separate evidence.

For a remote Restart, Stop, LAN change or selective revocation, keep the phone in the foreground without tapping and timestamp the host action and the first changed phone state. Take a later observation if the first screen is unchanged. For background recovery, leave the app once, return, then explicitly reconnect with the saved credential. Observe the host's registration, active connection and authentication separately. To test history delivery, seed distinguishable entries before connecting and append two new markers on the same connection. Read transcript markers from the conversation. For DCS outcomes, open **Settings → Observed actions** within Native conversation. Compare row order and multiplicity with the host event IDs and sequence. The UI can deduplicate repeated events. After a restart, check when the old entries clear.

## Record the result and release the fixture

For each claim record the candidate, actual peers and transport, action, expected event, observed event and first failure. Include timestamps from both ends, the test count (including ignored or filtered cases), exit status and any unobserved step. Separate a rebuilt candidate from an older installed app, and identify the SHA for any reused evidence.

At final teardown revoke test registrations, disable the test LAN listener and stop owned processes. Verify that test listeners, socket paths and temporary Keychain items are gone and that pre-existing resources remain. Preserve the agreed installation and credentials between joint test windows. Before removing a worktree, retain a sanitized result and log digest at an agreed durable location. Keep raw logs in a private directory. Match retained copies to their digests before removing local evidence and note any cleanup still owed by a remote operator. Exclude invitation codes, tokens, device identifiers and private addresses from shared logs.
