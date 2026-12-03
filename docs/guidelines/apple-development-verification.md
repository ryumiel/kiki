# Debugging and testing Kiki and Rio on Apple platforms

Choose the smallest setup that includes both ends of the behavior you want to observe. For example, to debug a disabled Start button on iPhone, inspect media readiness on the phone. To verify that Start succeeded, compare the app transition with the reply from the selected Rio host.

| Question | First check | What to observe |
| --- | --- | --- |
| Can the Rust client exchange fixture audio with legacy TypeScript Rio? | On Apple Silicon, run `npm run test:legacy-offline-native` (Unix socket) and `npm run test:legacy-offline-remote` (loopback TCP). | Peer attachment, synthetic capture, playback counts and recovery on each v2 transport. |
| Can the client start a General operation with Go Rio? | From `kiki-rio/`, run `go run ./cmd/kiki-rio --isolated -provider deterministic -listen 127.0.0.1:0`. Enter `tcp+v3://127.0.0.1:<reported-port>` in the [Mac v3 client](../ipc/remote-client.md#run-v3-on-one-mac). | Same-connection hello, media readiness, Start and End. Check that a fresh Start succeeds. |
| Does macOS Integration accept local administration? | From the repository root, run `cargo test --locked -p kiki-api --test integration_admin_process`. For both actual apps, run the [Frontend and Integration lifecycle check](../getting-started.md#macos-frontend-and-integration-lifecycle). | The first suite launches a peer process. The lifecycle driver exercises product commands in two WebViews and checks what survives Quit. |
| Does the packaged app contain a working Go Rio? | Run `node scripts/macos-rio-sidecar-smoke.mjs "$APP"` with `APP` set to the built Kiki.app path. | The bundled executable has the expected architecture, opens its isolated listener and exits. |
| Does the iOS build link and does the UI respond? | Use the [Simulator build and install instructions](../ipc/remote-client.md#ios-build-install-and-run), then the [native XCUITest driver](../ipc/remote-client.md#native-xcuitest-driver). | Record compile/link, launch and the observed UI transitions separately. |
| Can a signed iPhone use the LAN, microphone and speaker? | Run the physical-device sequence below with the installed test build and the intended Rio implementation. | Record enrollment, Start, capture, playback and listening individually. |

For broader device-free checks use `npm run validate:macos-preparation`. For default-feature tests, including native recognition, follow [macOS native setup](../getting-started.md#macos-native-tests). Release and platform qualification have their own [activation and evidence procedure](../ci/pipeline-architecture.md#apple-qualification-workload).

## Identify the candidate and isolate the run

Use a dedicated checkout. Record the requested remote ref, compare its fetched SHA with `git rev-parse HEAD`, and record `git rev-parse 'HEAD^{tree}'`, the tested base, and `git status --short`. Identify each independently built peer, app and test runner. For a signed app, preserve the archive or IPA digest and its build-to-commit record. If only installed metadata is available, report the bundle ID, version and build and mark its source SHA unknown.

Record the OS, architecture and applicable Rust, Go, Node and Xcode versions. Before starting a fixture, identify the existing listeners and processes. Use an unused port, disposable data roots and a short test home. The full macOS activation socket path must fit in 103 UTF-8 bytes. A separate home isolates files, but macOS can still use the login Keychain. Use a test account or identified test entries. For a shared phone, agree on the device window and which app, registrations and permissions may change.

If a configuration storage test reports `UnsafePath`, record which temporary root the test used. Retry the same test with `TMPDIR` set to a fresh private directory under the test user's home, then rerun the aggregate with that setting. Keep the original error and the retry result. Remove the temporary root after its consumers exit.

## Mac process, pairing and reconnect checks

**Local administration.** Inspect the individual macOS test names and counts in the process suite. A successful current-version hello proceeds to subscription and state hydration. For an older well-formed reply, look for rejection before subscription and EOF at the peer. For wrong credentials, wrong targets or malformed input, inspect the fixture's side-effect checks. If Connect / Recover fails, distinguish a missing socket, a stale socket with no listener and a live service returning an error. Inspect the owner before touching the path. [Managed IPC process proof](../ipc/integration-admin.md#common-adapter-and-reproducible-macos-proof)

**Pairing.** Start a test-owned [protected deterministic Rio](../../kiki-rio/README.md#protected-deterministic-rio) in the Mac login session. In each product's pairing UI, issue a separate invitation and pair that installation. Confirm that Frontend and Integration appear as distinct registrations even on the same Mac. Quit and reopen each app, then restart the same Rio profile and check saved-credential authentication. Revoke just one test registration. Observe whether its active connection retires, whether its next authentication fails, and whether the other installation's already-open connection survives. Record the surviving connection before reconnecting that app. A reconnect exercises saved credentials on a new connection. [Desktop pairing controls](../../desktop/README.md#standalone-and-remote-rio)

If enrollment fails, check the target instance, invitation replacement or expiry, and login Keychain access. If a host moved, retry the saved pin against its new address. For an identity-change control, use a different test host at the old address and observe rejection. For a CLI-only reproduction, run `go test -count=1 -v ./cmd/kiki-rio -run '^TestProtectedPairingThroughCLI$'` from `kiki-rio/` in a test login session with the managed service slot free.

**Protected Integration.** Launch the candidate Integration with `--protected-rio tls+v3://<numeric-address>:<port>` using its paired test profile. Match authentication, v3 hello and media readiness to one TLS connection. Disconnect the fixture peer, then look for all three on the new connection. When testing LAN controls, first observe refusal with LAN disabled. Enable the private test endpoint, pair from the other device, disable LAN during the connection, then re-enable it and retry with the saved credential. Keep invitation codes out of captures and logs. [Protected LAN controls](../ipc/rio-local-lifecycle.md#manage-protected-lan-access)

**Operation recovery.** Record which process owns Rio. App-owned recovery can reuse its child PID and Quit should retire it. Check an independently launched Rio by reconnecting after app exit. For a delayed Start with a deterministic fixture, record when the server answers and when the client stops waiting. After End during setup or delayed media, try a fresh Start on the same connection and check for late audio from the previous operation. Use the candidate's deadlines and identify any injected delay or synthetic PCM in the report.

## Signed iPhone on a test LAN

1. **Identify the installed app.** With the phone paired to Xcode and unlocked, select the physical device and set `DEVICE` and `BUNDLE_ID` to the intended identifiers. Check the app before launching it.

   ```sh
   xcrun devicectl list devices
   xcrun devicectl device info apps --device "$DEVICE" --bundle-id "$BUNDLE_ID"
   xcrun devicectl device process launch --device "$DEVICE" "$BUNDLE_ID"
   ```

2. **Choose the route.** For Go v3, enable the test LAN endpoint, enter the numeric host and port, pair using the secure prompt and reconnect with the saved credential. For legacy TypeScript DCS or Fallon, restart each test host on its configured trusted LAN endpoint. Confirm the old PID exited and the new PID owns the listener. Check each host on loopback first. A simulated DCS Core should report ready, while Fallon Training reports Core as `not_applicable`. Then verify phone-to-host reachability and Local Network permission. Enter the full numeric `tcp://` address on the phone and check the displayed text before tapping **Connect / Recover**. [Protected iPhone setup](../ipc/remote-client.md#iphone-v3-on-a-paired-rio-host) · [Legacy compatibility](../ipc/remote-client.md#legacy-iphone-tcp-compatibility)

3. **Observe the phone.** Use the handset or, when available, its interactive screen in Xcode Device Hub (`com.apple.dt.Devices`). Select the physical iPhone. Take a fresh screenshot after each tap and locate the next control on the current screen. The Mac window's accessibility tree can stay unchanged while the phone UI changes. For repeatable gestures, target the installed test app's bundle ID in the XCUITest runner and identify the runner build separately.

4. **Check the session.** Confirm the displayed mode (DCS or **Training** for Fallon) and **Ready to start**. Tap **Start** once, then correlate **Session active** with the host's accepted Start on that connection (legacy `ok / operation_started`). Tap **End** and correlate its reply too. For protected General, check authentication first, then **Enable audio** and media readiness. If the phone shows `media_not_ready`, record the permission and audio route, the exact status and whether Start is enabled. Record later steps as unobserved if the run stops here.

5. **Check physical audio when it matters.** End remote screen interaction for acoustic checks. Hold PTT on the handset or with a runner bound to that app. Wait for this press's native `capture_started` before speaking or playing the stimulus. Silence the stimulus, release PTT, and correlate capture, reply PCM, playback completion and what the listener heard. For shared voice, listeners at both devices observe the same reply interval. Compare conversation identity and transcript order on both displays through handoff or reconnect. [Physical handoff and diagnosis](../ipc/remote-client.md#physical-iphone-and-windows-voice-handoff-protected-v3)

## Record the result and release the fixture

For each claim record the candidate, actual peers and transport, action, expected event, observed event and first failure. Include timestamps from both ends, the test count (including ignored or filtered cases), exit status and any unobserved step. Separate a rebuilt candidate from an older installed app, and identify the SHA for any reused evidence.

At final teardown revoke test registrations, disable the test LAN listener and stop owned processes. Verify that test listeners, socket paths and temporary Keychain items are gone and that pre-existing resources remain. Preserve the agreed installation and credentials between joint test windows. Before removing a worktree, retain a sanitized result and log digest at an agreed durable location. Exclude invitation codes, tokens, device identifiers and private addresses from shared logs.
