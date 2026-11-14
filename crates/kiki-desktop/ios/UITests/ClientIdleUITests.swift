import XCTest

/// Public accessibility only: this runner controls the separately installed app.
final class ClientIdleUITests: XCTestCase {
    func testInstalledClientIdleControls() throws {
        continueAfterFailure = false
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        XCTContext.runActivity(named: "KIKI_UI_PHASE idle-probe") { _ in
            app.activate()
            XCTAssertTrue(app.wait(for: .runningForeground, timeout: 30), "Installed Kiki did not reach foreground")
            let endpoint = app.textFields["Rio Host"].firstMatch
            XCTAssertTrue(endpoint.waitForExistence(timeout: 30), "Rio Host field unavailable: \(app.debugDescription)")
            let connect = app.buttons["Connect / Recover"].firstMatch
            let start = app.buttons["Start"].firstMatch
            // WKWebView exposes the aria-pressed PTT control as a Switch.
            let ptt = app.switches["PTT"].firstMatch
            XCTAssertTrue(connect.waitForExistence(timeout: 5))
            XCTAssertTrue(start.waitForExistence(timeout: 5))
            XCTAssertTrue(ptt.waitForExistence(timeout: 5), "PTT control unavailable: \(app.debugDescription)")
            XCTAssertTrue(endpoint.isEnabled)
            XCTAssertTrue(connect.isEnabled)
            XCTAssertFalse(start.isEnabled, "Idle probe requires a disconnected client; no operation is admitted")
            XCTAssertFalse(ptt.isEnabled, "Idle probe must not capture or connect")
            XCTAssertTrue(app.buttons["End"].firstMatch.exists)
        }
    }

    /// Passive normal-app observation only: no Connect, permissions or media.
    func testAudioStatusIdleObservationAndForegroundResync() throws {
        continueAfterFailure = false
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        app.activate()
        try requireIdle(app)
        XCTAssertTrue(app.staticTexts["Disconnected"].exists, "Passive panel probe requires a disconnected app")
        let toggle = app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", "Audio status")).firstMatch
        XCTAssertTrue(toggle.waitForExistence(timeout: 30) && toggle.isHittable)
        toggle.tap()
        try waitUntil("passive current audio observation") {
            app.staticTexts["Observing"].exists && app.staticTexts["Uninitialized"].exists
        }
        XCTAssertFalse(app.buttons["Start"].firstMatch.isEnabled)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 10))
        app.activate()
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: 30))
        try waitUntil("foreground audio observation resynchronized") {
            app.staticTexts["Observing"].exists && app.staticTexts["Uninitialized"].exists
        }
        XCTAssertFalse(app.buttons["Start"].firstMatch.isEnabled)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
    }

    func testConnectedForegroundDoesNotResumeOperation() throws {
        continueAfterFailure = false
        _ = try configuredEndpoint()
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        app.activate()

        // Permit the natural visibility transition used to recover observation on
        // builds where a cold document starts unfocused.
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 10))
        app.activate()
        try requireIdle(app)
        // The owned simulator is seeded with the fixture endpoint. The Host's
        // hello confirms the destination without relying on truncated AX text.
        let connect = app.buttons["Connect / Recover"].firstMatch
        XCTAssertTrue(connect.isEnabled && connect.isHittable)
        connect.tap()
        try settlePermissions(app, allowLAN: true, requireLANPrompt: false)
        try waitUntil("General fixture ready after Connect") {
            app.staticTexts["General"].exists && app.staticTexts["Ready to start"].exists
        }
        try startGeneral(app)
        print("KIKI_UI_PHASE CONNECTED_BEFORE_BACKGROUND")

        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 10))
        app.activate()
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: 30))
        try requireRetiredAndEmpty(app)
        print("KIKI_UI_PHASE DISCONNECTED_AFTER_FOREGROUND")
    }

    func testLocalNetworkDenialThenExplicitRecovery() throws {
        #if targetEnvironment(simulator)
        throw XCTSkip("Local Network privacy acceptance requires a physical iPhone")
        #else
        continueAfterFailure = false
        let endpoint = try configuredEndpoint()
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        app.activate()
        try requireIdle(app)
        // Public app-scoped reset can terminate Kiki; this is idle re-prompting,
        // not proof of revocation during an active operation.
        app.terminate()
        app.resetAuthorizationStatus(for: .localNetwork)
        app.activate()
        try enterEndpointAndConnect(app, endpoint)
        try settlePermissions(app, allowLAN: false, requireLANPrompt: true)
        XCTAssertTrue(app.staticTexts["Disconnected"].exists)
        XCTAssertFalse(app.buttons["Start"].firstMatch.isEnabled)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        print("KIKI_UI_PHASE LAN_DENIED_IDLE")

        app.terminate()
        app.resetAuthorizationStatus(for: .localNetwork)
        app.activate()
        try requireIdle(app)
        try enterEndpointAndConnect(app, endpoint)
        try settlePermissions(app, allowLAN: true, requireLANPrompt: true)
        try waitUntil("explicit recovery reaches idle readiness") {
            app.staticTexts["Ready to start"].exists
        }
        XCTAssertTrue(app.buttons["Start"].firstMatch.isEnabled)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        print("KIKI_UI_PHASE LAN_ALLOWED_EXPLICIT_RECOVERY_IDLE")
        #endif
    }

    func testMicrophoneDenialThenExplicitRecovery() throws {
        #if targetEnvironment(simulator)
        throw XCTSkip("Issue-required physical microphone permission case; simulator equivalent is separate")
        #else
        continueAfterFailure = false
        let endpoint = try configuredEndpoint()
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        app.activate()
        try requireIdle(app)
        app.terminate()
        app.resetAuthorizationStatus(for: .microphone)
        app.activate()
        try enterEndpointAndConnect(app, endpoint)
        try settlePermissions(app, allowLAN: true, requireLANPrompt: false, allowMic: false, requireMicPrompt: true)
        XCTAssertFalse(app.buttons["Start"].firstMatch.isEnabled)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        print("KIKI_UI_PHASE MIC_DENIED_IDLE")
        app.terminate()
        app.resetAuthorizationStatus(for: .microphone)
        app.activate()
        try enterEndpointAndConnect(app, endpoint)
        try settlePermissions(app, allowLAN: true, requireLANPrompt: false, allowMic: true, requireMicPrompt: true)
        XCTAssertTrue(app.buttons["Start"].firstMatch.isEnabled)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        print("KIKI_UI_PHASE MIC_ALLOWED_EXPLICIT_RECOVERY_IDLE")
        #endif
    }

    /// Root-selected silent diagnostic, not an acoustic/provider qualification.
    /// Pair with fresh native capture_started/release records for actual admission.
    func testSilentFirstPTTEndAndExplicitRecovery() throws {
        continueAfterFailure = false
        let endpoint = try configuredEndpoint()
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        app.activate()
        try connectGeneralIdle(app, endpoint: endpoint)
        try startGeneral(app)
        try holdPTT(app, phase: "SILENT_FIRST", seconds: 2)
        try waitUntil("silent release keeps operation usable") {
            app.staticTexts["Session active"].exists && app.switches["PTT"].firstMatch.isEnabled
        }
        try endAndRequireIdleClosure(app)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        // Retire the attachment with a genuine lifecycle transition, without
        // another media attempt. Foreground return grants no automatic recovery.
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 10))
        app.activate()
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: 30))
        try waitUntil("foreground requires explicit recovery") { app.staticTexts["Disconnected"].exists }
        XCTAssertFalse(app.buttons["Start"].firstMatch.isEnabled)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        app.buttons["End"].firstMatch.tap()
        try waitUntil("End after retired worker remains safe idle") {
            app.staticTexts["Disconnected"].exists && !app.switches["PTT"].firstMatch.isEnabled
        }
        XCTAssertFalse(app.staticTexts["client command queue is full"].exists)
        try connectGeneralIdle(app, endpoint: endpoint)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        XCTAssertTrue(app.buttons["Start"].firstMatch.isEnabled)
        try requireEmptyTranscript(app)
        print("KIKI_UI_PHASE SILENT_END_RETIRED_WORKER_RECOVER_IDLE")
    }

    func testGeneralAudioTurn() throws {
        continueAfterFailure = false
        let endpoint = try configuredEndpoint()
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        app.activate()
        try requireIdle(app)
        try enterEndpointAndConnect(app, endpoint)
        try settlePermissions(app, allowLAN: true, requireLANPrompt: false)
        try waitUntil("General idle readiness") {
            app.staticTexts["Ready to start"].exists && app.staticTexts["General"].exists
        }
        let start = app.buttons["Start"].firstMatch
        XCTAssertTrue(start.isEnabled && start.isHittable)
        start.tap()
        try waitUntil("explicit Start admitted") { app.staticTexts["Session active"].exists }
        let previous = try responseEntryCount(app)
        try holdPTT(app, phase: "GENERAL", seconds: 19)
        let expected = ProcessInfo.processInfo.environment["KIKI_UI_EXPECTED_RESPONSE_FRAGMENT"]?
            .trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        try waitForFreshResponse(app, after: previous, fragments: expected.isEmpty ? [] : [[expected]])
        print("KIKI_UI_PHASE GENERAL_RESPONSE_VISIBLE_LISTEN_WINDOW_BEGIN")
        // Observation time only. This neither observes nor proves playback completion.
        RunLoop.current.run(until: Date().addingTimeInterval(30))
        print("KIKI_UI_PHASE GENERAL_LISTEN_WINDOW_END")
        try endAndRequireIdleClosure(app)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
    }

    /// One app activation and operation: no runner restart between radio turns.
    func testTrainingFallonContinuousJourney() throws {
        continueAfterFailure = false
        let endpoint = try configuredEndpoint()
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        app.activate()
        try requireIdle(app)
        try enterEndpointAndConnect(app, endpoint)
        try settlePermissions(app, allowLAN: true, requireLANPrompt: false)
        try waitUntil("Training idle readiness") {
            app.staticTexts["Ready to start"].exists && app.staticTexts["Training"].exists
        }
        app.buttons["Start"].firstMatch.tap()
        try waitUntil("explicit Training Start admitted") { app.staticTexts["Session active"].exists }
        // Lesson facts: docs/specs/radio-training-fallon-departure.md.
        // These are UI journey expectations, not a client-side grading policy.
        try trainingTurn(app, phase: "FALLON_BEGIN", fragments: [
            ["gunfighter one one", "gunfighter 11", "gunfighter eleven", "gunfighter 1 1"],
            ["fallon"], ["holding short"], ["31 left", "31l", "three one left"],
            ["ready for departure", "ready for takeoff"]
        ])
        try trainingTurn(app, phase: "FALLON_INITIAL_CALL", fragments: [
            ["gunfighter one one", "gunfighter 11", "gunfighter eleven", "gunfighter 1 1"],
            ["31 left", "31l", "three one left"],
            ["cleared for takeoff", "cleared to take off"],
            ["040", "zero four zero"], ["360.2", "three six zero point two"]
        ])
        try trainingTurn(app, phase: "FALLON_READBACK", fragments: [
            ["readback correct", "read back correct"], ["drill complete", "drill is complete"]
        ])
        try endAndRequireIdleClosure(app)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        print("KIKI_UI_PHASE FALLON_END_IDLE")
    }

    /// Parent closes/restarts only its real Training Host after accepted clearance
    /// playback completion. UI/time alone cannot establish that loss boundary.
    func testTrainingFallonLossThenFreshBriefing() throws {
        continueAfterFailure = false
        let endpoint = try configuredEndpoint()
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        app.activate()
        try requireIdle(app)
        try enterEndpointAndConnect(app, endpoint)
        try settlePermissions(app, allowLAN: true, requireLANPrompt: false)
        try waitUntil("Training idle readiness") {
            app.staticTexts["Ready to start"].exists && app.staticTexts["Training"].exists
        }
        try requireEmptyTranscript(app)
        app.buttons["Start"].firstMatch.tap()
        try waitUntil("explicit Training Start admitted") { app.staticTexts["Session active"].exists }
        // Lesson facts: docs/specs/radio-training-fallon-departure.md.
        // The same initial brief must appear again after a fresh operation.
        let briefing = [
            ["gunfighter one one", "gunfighter 11", "gunfighter eleven", "gunfighter 1 1"],
            ["fallon"], ["holding short"], ["31 left", "31l", "three one left"],
            ["ready for departure", "ready for takeoff"]
        ]
        try trainingTurn(app, phase: "FALLON_LOSS_BEGIN", fragments: briefing)
        try trainingTurn(app, phase: "FALLON_LOSS_INITIAL_CALL", fragments: [
            ["gunfighter one one", "gunfighter 11", "gunfighter eleven", "gunfighter 1 1"],
            ["31 left", "31l", "three one left"],
            ["cleared for takeoff", "cleared to take off"],
            ["040", "zero four zero"], ["360.2", "three six zero point two"]
        ])
        // Parent observes the actual accepted native completion before closing
        // the Host TCP connection, then restarts Training at this same endpoint.
        print("KIKI_UI_PHASE FALLON_LOSS_AWAIT_HOST_CLOSE")
        try requireRetiredAndEmpty(app)
        print("KIKI_UI_PHASE FALLON_LOSS_RETIRED_EMPTY")
        try enterEndpointAndConnect(app, endpoint)
        try settlePermissions(app, allowLAN: true, requireLANPrompt: false)
        try waitUntil("fresh Training idle readiness after explicit Recover") {
            app.staticTexts["Ready to start"].exists && app.staticTexts["Training"].exists
        }
        try requireEmptyTranscript(app)
        XCTAssertTrue(app.buttons["Start"].firstMatch.isEnabled)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        print("KIKI_UI_PHASE FALLON_LOSS_EXPLICIT_RECOVERY_IDLE")
        app.buttons["Start"].firstMatch.tap()
        try waitUntil("explicit fresh Training Start admitted") { app.staticTexts["Session active"].exists }
        try requireEmptyTranscript(app)
        try trainingTurn(app, phase: "FALLON_LOSS_FRESH_BEGIN", fragments: briefing)
        guard let fresh = freshResponse(app, after: 0) else {
            XCTFail("Fresh briefing missing after explicit recovery and Start")
            throw FlowFailure.unexpectedState
        }
        for priorResult in ["readback correct", "read back correct", "drill complete", "drill is complete"] {
            XCTAssertFalse(fresh.contains(priorResult), "Fresh briefing must not resume the prior evaluation")
        }
        try endAndRequireIdleClosure(app)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        print("KIKI_UI_PHASE FALLON_LOSS_FRESH_BRIEF_END_IDLE")
    }

    /// Simulator proof of fresh-entry selection; use only the deterministic Host.
    func testFixtureFreshResponseProgression() throws {
        continueAfterFailure = false
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        app.activate()
        try requireIdle(app)
        try enterEndpointAndConnect(app, try configuredEndpoint())
        try settlePermissions(app, allowLAN: true, requireLANPrompt: false)
        try waitUntil("General fixture readiness") { app.staticTexts["General"].exists && app.staticTexts["Ready to start"].exists }
        app.buttons["Start"].firstMatch.tap()
        try waitUntil("fixture Start admitted") { app.staticTexts["Session active"].exists }
        for turn in 1...2 {
            let before = try responseEntryCount(app)
            XCTAssertNil(freshResponse(app, after: before), "An old response must not satisfy a new turn")
            try holdPTT(app, phase: "FRESH_FIXTURE_\(turn)", seconds: 1)
            try waitForFreshResponse(app, after: before, fragments: [["deterministic fixture tone"]])
            // Fixture media is exactly one second. This is settling time only;
            // the Host's accepted complete ledger supplies completion evidence.
            RunLoop.current.run(until: Date().addingTimeInterval(2))
        }
        try endAndRequireIdleClosure(app)
    }

    private let responseRoles: Set<String> = ["Rio", "Tower", "Instructor"]

    private func namedSnapshot(_ name: String, in node: XCUIElementSnapshot) -> XCUIElementSnapshot? {
        // WKAccessibility exposes this named region with its role suffix.
        if node.label == name || node.label == "\(name), region" { return node }
        for child in node.children {
            if let match = namedSnapshot(name, in: child) { return match }
        }
        return nil
    }

    private func transcriptLabels(_ app: XCUIApplication) -> [String]? {
        guard let snapshot = try? app.snapshot(),
              let region = namedSnapshot("Conversation transcript", in: snapshot) else { return nil }
        return snapshotStaticTextLabels(region)
    }

    private func responseEntryCount(labels: [String]?) throws -> Int {
        guard let labels else { throw FlowFailure.unexpectedState }
        return labels.filter { responseRoles.contains($0) }.count
    }

    private func responseEntryCount(_ app: XCUIApplication) throws -> Int {
        try responseEntryCount(labels: transcriptLabels(app))
    }

    private func freshResponse(labels: [String], after previousCount: Int) -> String? {
        let entries = labels.indices.filter { responseRoles.contains(labels[$0]) }
        guard entries.count > previousCount, let last = entries.last, last + 1 < labels.count else { return nil }
        let body = labels[last + 1].trimmingCharacters(in: .whitespacesAndNewlines)
        guard !body.isEmpty && !responseRoles.contains(body) && body != "Pilot" else { return nil }
        return body.lowercased().replacingOccurrences(of: "-", with: " ")
            .replacingOccurrences(of: "\\s+", with: " ", options: .regularExpression)
    }

    private func freshResponse(_ app: XCUIApplication, after previousCount: Int) -> String? {
        guard let labels = transcriptLabels(app) else { return nil }
        // Only immutable labels within the transcript region are eligible. An
        // empty latest role cannot bind a footer or a historical response body.
        return freshResponse(labels: labels, after: previousCount)
    }

    func testPermissionSnapshotIdleObservation() throws {
        continueAfterFailure = false
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        app.activate()
        try requireIdle(app)
        try enterEndpointAndConnect(app, try configuredEndpoint())
        try settlePermissions(app, allowLAN: true, requireLANPrompt: false)
        XCTAssertNotNil(transcriptLabels(app), "Immutable transcript region must be observable")
        XCTAssertNil(freshResponse(app, after: 0), "Idle empty transcript must not count as a response")
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
    }

    func testFreshResponseObservationGuards() throws {
        for labels in [[], ["Rio"], ["Rio", "  \n "], ["Rio", "Pilot"]] {
            XCTAssertNil(freshResponse(labels: labels, after: 0))
        }
        XCTAssertNil(freshResponse(labels: ["Rio", "old"], after: 1))
        XCTAssertNil(freshResponse(labels: ["Rio", "old", "Pilot", "spoken", "Rio"], after: 1))
        XCTAssertEqual(freshResponse(labels: ["Rio", "old", "Rio", " NEW\n BODY "], after: 1), "new body")
        // A failed pre-PTT observation must stop the journey even if the next
        // snapshot recovers with a retained response from the preceding turn.
        let retained = ["Rio", "retained response"]
        var stimulusRequested = false
        do {
            let baseline = try responseEntryCount(labels: nil)
            stimulusRequested = true
            XCTAssertNil(freshResponse(labels: retained, after: baseline), "Retained response qualified against an unavailable baseline")
            XCTFail("Unavailable baseline did not stop the journey")
        } catch FlowFailure.unexpectedState {
            // The same thrown state stops production callers before holdPTT.
        }
        XCTAssertFalse(stimulusRequested, "Stimulus requested without an observed baseline")
        let retainedBaseline = try responseEntryCount(labels: retained)
        XCTAssertNil(freshResponse(labels: retained, after: retainedBaseline))
        let emptyBaseline = try responseEntryCount(labels: [])
        XCTAssertEqual(emptyBaseline, 0, "An observed empty transcript is a valid baseline")
        XCTAssertNil(freshResponse(labels: [], after: emptyBaseline))
        XCTAssertEqual(freshResponse(labels: ["Rio", "new response"], after: emptyBaseline), "new response")
    }

    private func waitForFreshResponse(_ app: XCUIApplication, after previousCount: Int, fragments: [[String]]) throws {
        try waitUntil("fresh response contains this turn's lesson facts", timeout: 90) {
            guard let text = self.freshResponse(app, after: previousCount) else { return false }
            return fragments.allSatisfy { alternatives in alternatives.contains { text.contains($0) } }
        }
        print("KIKI_UI_PHASE FRESH_RESPONSE_VISIBLE count=\(try responseEntryCount(app))")
    }

    private func trainingTurn(_ app: XCUIApplication, phase: String, fragments: [[String]]) throws {
        let previous = try responseEntryCount(app)
        try holdPTT(app, phase: phase, seconds: 19)
        try waitForFreshResponse(app, after: previous, fragments: fragments)
        print("KIKI_UI_PHASE \(phase)_LISTEN_WINDOW_BEGIN seconds=30")
        // Root observes actual full audio/Host completion. Elapsed time and
        // enabled PTT are not proof that clearance playback has completed.
        RunLoop.current.run(until: Date().addingTimeInterval(30))
        print("KIKI_UI_PHASE \(phase)_LISTEN_WINDOW_END")
    }

    func testFixtureCaptureLossThenExplicitRecovery() throws {
        try fixtureLossThenRecovery(phase: "CAPTURE_LOSS")
    }

    func testFixturePlaybackLossThenExplicitRecovery() throws {
        try fixtureLossThenRecovery(phase: "PLAYBACK_LOSS")
    }

    private func fixtureLossThenRecovery(phase: String) throws {
        continueAfterFailure = false
        let endpoint = try configuredEndpoint()
        guard let recovery = ProcessInfo.processInfo.environment["KIKI_UI_RECOVERY_ENDPOINT"], !recovery.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_KIKI_UI_RECOVERY_ENDPOINT to a separately prestarted General fixture")
        }
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        app.activate()
        try connectGeneralIdle(app, endpoint: endpoint)
        try startGeneral(app)
        // Host fault modes fence at the first admitted input frame or partial
        // playback acknowledgement. No timed Host restart or acoustic input needed.
        // Cold physical VP graph setup can exceed one second; allow native PCM
        // admission before release so the Host can trigger the selected fault.
        try holdPTT(app, phase: phase, seconds: 3)
        try requireRetiredAndEmpty(app)
        print("KIKI_UI_PHASE \(phase)_RETIRED")
        try connectGeneralIdle(app, endpoint: recovery)
        try requireEmptyTranscript(app)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        print("KIKI_UI_PHASE \(phase)_EXPLICIT_RECOVERY_IDLE")
        try startGeneral(app)
        try requireEmptyTranscript(app)
        try endAndRequireIdleClosure(app)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        print("KIKI_UI_PHASE \(phase)_FRESH_START_END_IDLE")
    }

    /// Operator actions are explicitly selected; this test cannot certify the
    /// physical route, lock or OS interruption from a UI retirement alone.
    func testOperatorMediaRetirementThenExplicitRecovery() throws {
        #if targetEnvironment(simulator)
        throw XCTSkip("Selected physical hardware/operator journey; fixture UI retirement is tested separately")
        #else
        continueAfterFailure = false
        let endpoint = try configuredEndpoint()
        guard let action = ProcessInfo.processInfo.environment["KIKI_UI_OPERATOR_ACTION"], !action.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_KIKI_UI_OPERATOR_ACTION to headset, lock or interruption")
        }
        guard ["headset", "lock", "interruption"].contains(action) else {
            XCTFail("Unknown operator action; no hardware action inferred")
            throw FlowFailure.unexpectedState
        }
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        app.activate()
        try connectGeneralIdle(app, endpoint: endpoint)
        try startGeneral(app)
        let phase = "OPERATOR_\(action.uppercased())"
        let ptt = app.switches["PTT"].firstMatch
        XCTAssertTrue(ptt.isEnabled && ptt.isHittable)
        print("KIKI_UI_PHASE \(phase)_PTT_REQUESTED hold_seconds=19")
        // The operator acts only after a fresh native capture_started marker.
        // Main-actor press is synchronous: never poll UIKit on a background task.
        ptt.press(forDuration: 19)
        print("KIKI_UI_PHASE \(phase)_GESTURE_RETURNED")
        // Do not query the PTT switch while locked/backgrounded or covered by Siri.
        if action == "lock" {
            try waitUntil("operator keeps app backgrounded until observed", timeout: 20) {
                app.state == .runningBackground || app.state == .runningBackgroundSuspended
            }
            print("KIKI_UI_PHASE OPERATOR_LOCK_BACKGROUND_OBSERVED_UNLOCK_AND_OPEN")
        } else {
            print("KIKI_UI_PHASE \(phase)_RESTORE_WINDOW_BEGIN seconds=30")
            // Observation window only: headset detach / real interruption dismissal
            // remains operator evidence, not an assertion based on elapsed time.
            RunLoop.current.run(until: Date().addingTimeInterval(30))
            print("KIKI_UI_PHASE \(phase)_RESTORE_WINDOW_END")
        }
        try waitUntil("operator returns existing app to usable foreground", timeout: 90) {
            app.state == .runningForeground && app.buttons["Connect / Recover"].firstMatch.isHittable
        }
        try requireRetiredAndEmpty(app)
        print("KIKI_UI_PHASE \(phase)_RETIRED_FOREGROUND")
        try connectGeneralIdle(app, endpoint: endpoint)
        try requireEmptyTranscript(app)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        try startGeneral(app)
        try requireEmptyTranscript(app)
        try endAndRequireIdleClosure(app)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        print("KIKI_UI_PHASE \(phase)_EXPLICIT_RECOVERY_START_END_IDLE")
        #endif
    }

    /// NC-05 local closure, not a promise that iOS readiness survives teardown.
    /// Connected cases explicitly Connect before their next Start; no auto-resume.
    private func endAndRequireIdleClosure(_ app: XCUIApplication) throws {
        app.buttons["End"].firstMatch.tap()
        try waitUntil("End closes operation and disables PTT") {
            !app.staticTexts["Session active"].exists && !app.switches["PTT"].firstMatch.isEnabled &&
                (app.staticTexts["Ready to start"].exists || app.staticTexts["Disconnected"].exists)
        }
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        if app.staticTexts["Disconnected"].exists { XCTAssertFalse(app.buttons["Start"].firstMatch.isEnabled) }
        print("KIKI_UI_PHASE END_LOCAL_CLOSURE_IDLE")
    }

    private func connectGeneralIdle(_ app: XCUIApplication, endpoint: String) throws {
        try requireIdle(app)
        try enterEndpointAndConnect(app, endpoint)
        try settlePermissions(app, allowLAN: true, requireLANPrompt: false)
        try waitUntil("General idle readiness after explicit Connect") {
            app.staticTexts["General"].exists && app.staticTexts["Ready to start"].exists
        }
        XCTAssertTrue(app.buttons["Start"].firstMatch.isEnabled)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
    }

    private func startGeneral(_ app: XCUIApplication) throws {
        XCTAssertTrue(app.buttons["Start"].firstMatch.isEnabled)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        app.buttons["Start"].firstMatch.tap()
        try waitUntil("explicit General Start admitted") {
            app.staticTexts["Session active"].exists && app.switches["PTT"].firstMatch.isEnabled
        }
    }

    private func requireEmptyTranscript(_ app: XCUIApplication) throws {
        try waitUntil("no previous transcript or replay") {
            app.staticTexts["No transcript. Start a session to begin a conversation."].exists
        }
        let observedCount = try responseEntryCount(app)
        XCTAssertEqual(observedCount, 0)
    }

    private func requireRetiredAndEmpty(_ app: XCUIApplication) throws {
        try waitUntil("retired attachment is disconnected with media controls disabled") {
            app.staticTexts["Disconnected"].exists &&
                !app.buttons["Start"].firstMatch.isEnabled && !app.switches["PTT"].firstMatch.isEnabled
        }
        try requireEmptyTranscript(app)
    }

    /// Diagnostic only: one explicit recovery, no permission reset or operation.
    func testExplicitIdleReadinessRecoveryOnce() throws {
        continueAfterFailure = false
        let endpoint = try configuredEndpoint()
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        app.activate()
        try requireIdle(app)
        print("KIKI_UI_PHASE IDLE_RECOVERY_ONCE_BEGIN")
        try enterEndpointAndConnect(app, endpoint)
        try waitUntil("one explicit recovery reaches media readiness", timeout: 40) {
            app.staticTexts["Ready to start"].exists
        }
        XCTAssertTrue(app.buttons["Start"].firstMatch.isEnabled)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        print("KIKI_UI_PHASE IDLE_RECOVERY_ONCE_READY")
    }

    func testEndpointRetentionAndReplacement() throws {
        continueAfterFailure = false
        let endpoint = try configuredEndpoint()
        let app = XCUIApplication(bundleIdentifier: "com.kiki.desktop")
        app.activate()
        try requireIdle(app)
        try enterEndpointAndConnect(app, endpoint)
        try settlePermissions(app, allowLAN: true, requireLANPrompt: false)
        let field = app.textFields["Rio Host"].firstMatch
        field.tap() // Caret placement must not matter when the value is retained.
        try enterEndpointAndConnect(app, endpoint)
        try settlePermissions(app, allowLAN: true, requireLANPrompt: false)
        XCTAssertEqual(field.value as? String, endpoint)
        field.tap()
        field.typeText("x") // Deliberately require replacement; never submit this value.
        XCTAssertNotEqual(field.value as? String, endpoint)
        try enterEndpointAndConnect(app, endpoint)
        try settlePermissions(app, allowLAN: true, requireLANPrompt: false)
        XCTAssertEqual(field.value as? String, endpoint)
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
    }

    private func configuredEndpoint() throws -> String {
        guard let endpoint = ProcessInfo.processInfo.environment["KIKI_UI_ENDPOINT"], !endpoint.isEmpty else {
            throw XCTSkip("Set TEST_RUNNER_KIKI_UI_ENDPOINT for this explicitly selected connected case")
        }
        return endpoint
    }

    private func requireIdle(_ app: XCUIApplication) throws {
        try waitUntil("known idle client; active operations are never reset by setup") {
            app.staticTexts["Disconnected"].exists || app.staticTexts["Ready to start"].exists || app.staticTexts["Check devices"].exists
        }
        XCTAssertFalse(app.switches["PTT"].firstMatch.isEnabled)
        if app.staticTexts["Check devices"].exists {
            XCTAssertFalse(app.buttons["Start"].firstMatch.isEnabled)
        }
    }

    private func enterEndpointAndConnect(_ app: XCUIApplication, _ endpoint: String) throws {
        let field = app.textFields["Rio Host"].firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 15) && field.isHittable)
        if (field.value as? String) == endpoint {
            print("KIKI_UI_PHASE ENDPOINT_RETAINED")
        } else {
            field.tap()
            let current = field.value as? String ?? ""
            if !current.isEmpty && current != field.placeholderValue {
                field.press(forDuration: 1.1)
                let selectAll = [app.menuItems["Select All"].firstMatch, app.buttons["Select All"].firstMatch]
                try waitUntil("public Select All edit menu") { selectAll.contains { $0.exists && $0.isHittable } }
                guard let choice = selectAll.first(where: { $0.exists && $0.isHittable }) else {
                    throw FlowFailure.unexpectedState
                }
                choice.tap()
                field.typeText(XCUIKeyboardKey.delete.rawValue)
            }
            field.typeText(endpoint)
        }
        XCTAssertEqual(field.value as? String, endpoint, "Endpoint helper must retain or replace the entire value")
        let connect = app.buttons["Connect / Recover"].firstMatch
        XCTAssertTrue(connect.isEnabled && connect.isHittable)
        connect.tap()
    }

    // Snapshot children are immutable attributes, not live indexed XCUIElements.
    private func firstPermissionDialog(_ node: XCUIElementSnapshot) -> XCUIElementSnapshot? {
        for child in node.children {
            if let dialog = firstPermissionDialog(child) { return dialog }
        }
        return node.elementType == .alert || node.elementType == .sheet ? node : nil
    }

    private func snapshotStaticTextLabels(_ node: XCUIElementSnapshot) -> [String] {
        let own = node.elementType == .staticText ? [node.label] : []
        return own + node.children.flatMap { snapshotStaticTextLabels($0) }
    }

    private func settlePermissions(_ app: XCUIApplication, allowLAN: Bool, requireLANPrompt: Bool, allowMic: Bool = true, requireMicPrompt: Bool = false) throws {
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        var answeredLAN = false
        var answeredMic = false
        var recoveredAfterMicGrant = false
        var recoveredAfterLANGrant = false
        let deadline = Date().addingTimeInterval(40)
        while Date() < deadline {
            var observation: (owner: XCUIApplication, dialog: XCUIElementSnapshot)?
            for owner in [system, app] {
                if let snapshot = try? owner.snapshot(), let dialog = firstPermissionDialog(snapshot) {
                    observation = (owner, dialog)
                    break
                }
            }
            if let observation {
                let text = snapshotStaticTextLabels(observation.dialog).joined(separator: " ")
                let lanPurpose = "Kiki connects to your configured Rio Host on your trusted local network."
                let micPurpose = "Kiki captures your voice only while an admitted push-to-talk utterance is held."
                let isLAN = text.contains(lanPurpose)
                let isMic = text.contains(micPurpose)
                let allow: Bool
                let resource: String
                let purpose: String
                if isLAN && !isMic {
                    allow = allowLAN
                    resource = "LAN"
                    purpose = lanPurpose
                    answeredLAN = true
                } else if isMic && !isLAN {
                    allow = allowMic
                    resource = "MIC"
                    purpose = micPurpose
                    answeredMic = true
                } else {
                    XCTFail("Unknown OS alert; no automatic approval: \(text)")
                    throw FlowFailure.unexpectedState
                }
                // Keep the resource purpose in the live tap query. A transition
                // to another permission cannot rebind the same Allow label.
                let kinds = NSPredicate(format: "elementType IN %@", [Int(XCUIElement.ElementType.alert.rawValue), Int(XCUIElement.ElementType.sheet.rawValue)])
                let knownPurpose = NSPredicate(format: "elementType == %ld AND label CONTAINS %@", Int(XCUIElement.ElementType.staticText.rawValue), purpose)
                let alert = observation.owner.descendants(matching: .any).matching(kinds).containing(knownPurpose).firstMatch
                let labels = allow ? ["Allow", "OK"] : ["Don’t Allow", "Don't Allow"]
                guard let button = labels.map({ alert.buttons[$0].firstMatch }).first(where: { $0.exists && $0.isHittable }) else {
                    XCTFail("Expected explicit permission choice missing: \(alert.debugDescription)")
                    throw FlowFailure.unexpectedState
                }
                print("KIKI_UI_PHASE PERMISSION_\(resource)_\(allow ? "ALLOW" : "DENY")")
                button.tap()
            } else if (!requireLANPrompt || answeredLAN) && (!requireMicPrompt || answeredMic) && app.buttons["Connect / Recover"].firstMatch.exists {
                if allowLAN && allowMic && app.staticTexts["Ready to start"].exists { return }
                if !allowLAN && app.staticTexts["Disconnected"].exists { return }
                if !allowMic && app.staticTexts["Check devices"].exists { return }
                if allowLAN && allowMic && answeredLAN && !recoveredAfterLANGrant && app.staticTexts["Disconnected"].exists {
                    print("KIKI_UI_PHASE LAN_GRANTED_EXPLICIT_RECOVER")
                    recoveredAfterLANGrant = true
                    app.buttons["Connect / Recover"].firstMatch.tap()
                }
                if allowLAN && allowMic && answeredMic && !recoveredAfterMicGrant && app.staticTexts["Check devices"].exists {
                    print("KIKI_UI_PHASE MIC_GRANTED_EXPLICIT_RECOVER")
                    recoveredAfterMicGrant = true
                    app.buttons["Connect / Recover"].firstMatch.tap()
                }
            }
            // State polling cadence, never evidence that a permission/action succeeded.
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        }
        XCTFail("Permission/setup did not reach its required observed state: \(app.debugDescription)")
        throw FlowFailure.unexpectedState
    }

    private func holdPTT(_ app: XCUIApplication, phase: String, seconds: TimeInterval) throws {
        let ptt = app.switches["PTT"].firstMatch
        XCTAssertTrue(ptt.isEnabled && ptt.isHittable)
        // This synchronous public gesture cannot poll UI while it is held.
        // REQUESTED only cues the operator to inspect the read-only device view.
        // External stimulus must wait for observed Transmitting, never this log.
        print("KIKI_UI_PHASE \(phase)_PTT_REQUESTED hold_seconds=\(seconds)")
        ptt.press(forDuration: seconds)
        print("KIKI_UI_PHASE \(phase)_PTT_RELEASED")
        try waitUntil("PTT released") { (ptt.value as? String) == "0" }
    }

    private func waitUntil(_ description: String, timeout: TimeInterval = 30, condition: @escaping () -> Bool) throws {
        let state = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in condition() }, object: nil)
        guard XCTWaiter.wait(for: [state], timeout: timeout) == .completed else {
            XCTFail("Timed out: \(description)")
            throw FlowFailure.unexpectedState
        }
    }

    private enum FlowFailure: Error { case unexpectedState }

}
