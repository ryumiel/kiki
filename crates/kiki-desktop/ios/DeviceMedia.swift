import AVFoundation
import AudioToolbox
import UIKit
import OSLog

// This signal carries a value token, never a pointer into Rust. Only lifecycle
// observers call it; audio callbacks exchange bounded native-owned memory only.
@_silgen_name("kiki_ios_media_retired")
private func signalRetired(_ token: UInt64)

@_silgen_name("kiki_ios_preparation_is_current")
private func preparationAuthorityIsCurrent(_ token: UInt64) -> Bool

private final class Range {
    let start: UInt64
    let end: UInt64
    var completedAt: UInt64?
    var completed: Bool { completedAt != nil }
    init(start: UInt64, end: UInt64) { self.start = start; self.end = end }
}

// Hardware identities are compared in memory only; diagnostics use port types.
private struct RouteIdentity: Equatable {
    struct Port: Equatable {
        let uid: String
        let type: String
        let channels: Int
    }
    var inputs: [Port]
    var outputs: [Port]
    init(_ route: AVAudioSessionRouteDescription) {
        inputs = route.inputs.map { Port(uid: $0.uid, type: $0.portType.rawValue, channels: $0.channels?.count ?? 0) }
        outputs = route.outputs.map { Port(uid: $0.uid, type: $0.portType.rawValue, channels: $0.channels?.count ?? 0) }
    }
    init(inputs: [Port], outputs: [Port]) { self.inputs = inputs; self.outputs = outputs }
    // VPIO can expose another raw input shape on the same physical port.
    // UID/type/cardinality remain strict; never log those private UID values.
    func hasSameInputHardware(as other: RouteIdentity) -> Bool {
        !inputs.isEmpty && inputs.count == other.inputs.count &&
            zip(inputs, other.inputs).allSatisfy { current, initial in
                !current.uid.isEmpty && !current.type.isEmpty &&
                    current.uid == initial.uid && current.type == initial.type
            }
    }
    func diagnostic(_ prefix: String) -> String {
        "\(prefix)_input_count=\(inputs.count) \(prefix)_output_count=\(outputs.count) \(prefix)_input_types=\(inputs.map { $0.type }.joined(separator: ",")) \(prefix)_output_types=\(outputs.map { $0.type }.joined(separator: ","))"
    }
}
private struct SessionConfiguration: Equatable {
    var category: String
    var mode: String
    var options: UInt
    static let desired = SessionConfiguration(category: AVAudioSession.Category.playAndRecord.rawValue,
        mode: AVAudioSession.Mode.voiceChat.rawValue,
        options: AVAudioSession.CategoryOptions([.defaultToSpeaker, .allowBluetoothHFP]).rawValue)
}
private struct SessionFacts: Equatable {
    var route: RouteIdentity
    var configuration: SessionConfiguration
    var sampleRate: Double
    var inputChannels: Int
    var outputChannels: Int
    var inputAvailable: Bool
    // Re-activating the unchanged VoiceChat category can publish the built-in
    // mic route before AVAudioSession reports its input channel count.
    // The later graph setup independently validates the actual media format.
    func matchesReactivatedInput(from initial: SessionFacts, prepared: SessionFacts) -> Bool {
        initial.configuration == .desired && initial.route.inputs.isEmpty &&
            configuration == .desired && prepared.configuration == .desired &&
            inputAvailable && prepared.inputAvailable && inputChannels > 0 && prepared.inputChannels == 0 &&
            sampleRate.isFinite && sampleRate > 0 && sampleRate == prepared.sampleRate &&
            outputChannels > 0 && outputChannels == prepared.outputChannels &&
            !route.outputs.isEmpty && route.outputs == prepared.route.outputs &&
            route.outputs.allSatisfy { !$0.uid.isEmpty && !$0.type.isEmpty && $0.channels > 0 } &&
            route.inputs.count == 1 && route.inputs[0].type == AVAudioSession.Port.builtInMic.rawValue &&
            route.hasSameInputHardware(as: prepared.route)
    }
    // This predicate applies only inside the owned VPIO setter, never after
    // admission. Only raw INPUT channels may change; processed IO is separately
    // checked by VoiceGraph and remains the converter's input format.
    func matchesVoiceProcessingSetup(from initial: SessionFacts) -> Bool {
        configuration == .desired && configuration == initial.configuration &&
            inputAvailable && initial.inputAvailable &&
            sampleRate.isFinite && sampleRate > 0 && sampleRate == initial.sampleRate &&
            outputChannels > 0 && outputChannels == initial.outputChannels &&
            !route.outputs.isEmpty && route.outputs == initial.route.outputs &&
            route.outputs.allSatisfy { !$0.uid.isEmpty && !$0.type.isEmpty && $0.channels > 0 } &&
            route.hasSameInputHardware(as: initial.route) &&
            inputChannels > 0 && initial.inputChannels > 0 &&
            route.inputs.allSatisfy { $0.channels > 0 } && initial.route.inputs.allSatisfy { $0.channels > 0 }
    }
    static func capture(_ session: AVAudioSession) -> SessionFacts {
        SessionFacts(route: RouteIdentity(session.currentRoute),
            configuration: SessionConfiguration(category: session.category.rawValue, mode: session.mode.rawValue, options: session.categoryOptions.rawValue),
            sampleRate: session.sampleRate, inputChannels: session.inputNumberOfChannels,
            outputChannels: session.outputNumberOfChannels, inputAvailable: session.isInputAvailable)
    }
}
private struct RouteChangeFacts {
    var reason: UInt?
    var previous: RouteIdentity?
    var current: SessionFacts
}
private struct InitialSetupRoute {
    var generation: UInt64
    var initial: SessionFacts
    var prepared: SessionFacts?
    var pending: RouteChangeFacts?
}

// One value snapshot only while this owner synchronously enables its new VPIO.
private struct VoiceProcessingSetup {
    let generation: UInt64
    let initial: SessionFacts
    var pending: RouteChangeFacts?
}
private typealias VoiceProcessingConfiguration = (_ enable: () throws -> Void) throws -> Void

// Passive app-lifetime observation. This path never creates an engine/node,
// activates a session, asks permission, installs a tap or plays audio.
@_silgen_name("kiki_ios_audio_status")
private func forwardAudioStatus(_ bytes: UnsafePointer<UInt8>, _ length: UInt32)

private struct AudioObservationFence {
    var revision: UInt32 = 0
    var owner: UInt64?
    mutating func advance(owner: UInt64?) -> UInt32 {
        self.owner = owner
        revision = revision == UInt32.max ? revision : revision + 1
        return revision
    }
    func matches(_ revision: UInt32, owner: UInt64?) -> Bool {
        self.revision == revision && self.owner == owner
    }
}

private final class AudioStatusObserver {
    static let shared = AudioStatusObserver()
    #if KIKI_MEDIA_TESTS
    var mainForTest: ((@escaping () -> Void) -> Void)?
    var ownerForTest: ((DeviceOwner, @escaping () -> Void) -> Void)?
    var deadlineForTest: ((@escaping () -> Void) -> (arm: (TimeInterval?) -> Void, cancel: () -> Void))?
    var nowForTest: (() -> TimeInterval)?
    var foregroundForTest: (() -> Bool)?
    var systemForTest: (() -> [String: Any]?)?
    var afterEncodingForTest: (() -> Void)?
    var sourcesForTest: ((@escaping (Notification.Name, UInt?) -> Void, @escaping () -> Void) -> (() -> Void))?
    #endif

    // Producer-side reduction: one queued drain, constant-size latest facts.
    // Never hold this lock across dispatch, foreign getters, or publication.
    private let ingress = NSLock()
    private var drainScheduled = false
    private var desiredStarted = false
    private weak var desiredMedia: DeviceOwner?
    private var desiredToken: UInt64?
    private var sourceEpoch: UInt64 = 0
    private var resetSources = false
    private var pendingForeground: Bool?
    private var pendingSession: String?
    private var pendingInvalidation = false

    // Remaining state belongs to the main queue.
    private var started = false
    private var queued = false
    private var inFlight = false
    private var foreground = false
    private var session = "not_requested"
    private var fence = AudioObservationFence()
    private weak var media: DeviceOwner?
    private var sourceCleanup: (() -> Void)?
    private var armDeadlineSource: ((TimeInterval?) -> Void)?
    private var cancelDeadlineSource: (() -> Void)?
    private var deadlineIdentity: UInt64 = 0
    private var deadlineDue: TimeInterval?

    private func mainAsync(_ work: @escaping () -> Void) {
        #if KIKI_MEDIA_TESTS
        if let mainForTest { mainForTest(work); return }
        #endif
        DispatchQueue.main.async { work() }
    }
    private func ownerAsync(_ owner: DeviceOwner, _ work: @escaping () -> Void) {
        #if KIKI_MEDIA_TESTS
        if let ownerForTest { ownerForTest(owner, work); return }
        #endif
        owner.control.async { work() }
    }
    private func foregroundNow() -> Bool {
        #if KIKI_MEDIA_TESTS
        if let foregroundForTest { return foregroundForTest() }
        #endif
        return UIApplication.shared.applicationState == .active
    }
    private func now() -> TimeInterval {
        #if KIKI_MEDIA_TESTS
        if let nowForTest { return nowForTest() }
        #endif
        return ProcessInfo.processInfo.systemUptime
    }
    // Caller holds ingress. Only the first producer allocates a main closure.
    private func needsDrain() -> Bool {
        guard !drainScheduled else { return false }
        drainScheduled = true
        return true
    }
    private func scheduleDrain(_ schedule: Bool) {
        if schedule { mainAsync { [self] in drainIngress() } }
    }
    private func publicationAllowed(clearing: Bool) -> Bool {
        ingress.lock()
        defer { ingress.unlock() }
        return desiredStarted && (clearing || !drainScheduled)
    }
    func start() {
        ingress.lock()
        guard !desiredStarted else { ingress.unlock(); return }
        desiredStarted = true
        sourceEpoch &+= 1
        let schedule = needsDrain()
        ingress.unlock()
        scheduleDrain(schedule)
    }
    func stop() {
        ingress.lock()
        desiredStarted = false
        sourceEpoch &+= 1 // Reject already delivered callbacks before main drains.
        resetSources = true
        desiredMedia = nil
        desiredToken = nil
        pendingForeground = nil // A new lifetime resynchronizes current app state.
        pendingSession = "unknown"
        pendingInvalidation = true
        let schedule = needsDrain()
        ingress.unlock()
        scheduleDrain(schedule)
    }
    func attach(_ owner: DeviceOwner) {
        ingress.lock()
        desiredMedia = owner
        desiredToken = owner.token
        pendingInvalidation = true
        let schedule = desiredStarted && needsDrain()
        ingress.unlock()
        scheduleDrain(schedule)
    }
    func detach(token: UInt64) {
        ingress.lock()
        guard desiredToken == token else { ingress.unlock(); return }
        desiredMedia = nil
        desiredToken = nil
        pendingInvalidation = true
        let schedule = desiredStarted && needsDrain()
        ingress.unlock()
        scheduleDrain(schedule)
    }
    func activated() {
        ingress.lock()
        pendingSession = "active_requested"
        let schedule = desiredStarted && needsDrain()
        ingress.unlock()
        scheduleDrain(schedule)
    }
    func changed() {
        ingress.lock()
        guard desiredStarted else { ingress.unlock(); return }
        let schedule = needsDrain()
        ingress.unlock()
        scheduleDrain(schedule)
    }
    private func sourceChanged(epoch: UInt64) {
        ingress.lock()
        guard desiredStarted && sourceEpoch == epoch else { ingress.unlock(); return }
        let schedule = needsDrain()
        ingress.unlock()
        scheduleDrain(schedule)
    }
    private func receiveNotification(_ name: Notification.Name, _ interruption: UInt?, epoch: UInt64) {
        ingress.lock()
        guard desiredStarted && sourceEpoch == epoch else { ingress.unlock(); return }
        if name == UIApplication.willResignActiveNotification || name == UIApplication.didEnterBackgroundNotification || name == UIScene.willDeactivateNotification {
            pendingForeground = false
            pendingInvalidation = true
        }
        if name == UIApplication.didBecomeActiveNotification || name == UIScene.didActivateNotification { pendingForeground = true }
        if name == AVAudioSession.interruptionNotification {
            pendingSession = interruption == AVAudioSession.InterruptionType.began.rawValue ? "interrupted" : "unknown"
            pendingInvalidation = true
        }
        if name == AVAudioSession.mediaServicesWereResetNotification {
            pendingSession = "unknown"
            pendingInvalidation = true
        }
        if name == AVAudioSession.routeChangeNotification || name == .AVAudioEngineConfigurationChange { pendingInvalidation = true }
        let schedule = needsDrain()
        ingress.unlock()
        scheduleDrain(schedule)
    }
    private func drainIngress() {
        ingress.lock()
        let shouldStart = desiredStarted
        let reset = resetSources
        let owner = desiredMedia
        let epoch = sourceEpoch
        let nextForeground = pendingForeground
        let nextSession = pendingSession
        let invalidate = pendingInvalidation
        resetSources = false
        pendingForeground = nil
        pendingSession = nil
        pendingInvalidation = false
        drainScheduled = false
        ingress.unlock()
        if reset || !shouldStart { stopOnMain() }
        guard shouldStart else { return }
        if !started {
            started = true
            foreground = foregroundNow()
            installSources(epoch: epoch)
        }
        let changedOwner = fence.owner != owner?.token
        media = owner
        if let nextForeground { foreground = nextForeground && foregroundNow() }
        if let nextSession { session = nextSession }
        requestOnMain(invalidate: invalidate || changedOwner)
    }
    private func installSources(epoch: UInt64) {
        let notification: (Notification.Name, UInt?) -> Void = { [weak self] name, value in self?.receiveNotification(name, value, epoch: epoch) }
        let volumeChanged: () -> Void = { [weak self] in self?.sourceChanged(epoch: epoch) }
        #if KIKI_MEDIA_TESTS
        if let sourcesForTest { sourceCleanup = sourcesForTest(notification, volumeChanged); return }
        #endif
        let names: [Notification.Name] = [UIApplication.didBecomeActiveNotification,
            UIApplication.willResignActiveNotification, UIApplication.didEnterBackgroundNotification,
            UIScene.didActivateNotification, UIScene.willDeactivateNotification,
            AVAudioSession.routeChangeNotification, AVAudioSession.interruptionNotification,
            AVAudioSession.mediaServicesWereResetNotification, .AVAudioEngineConfigurationChange]
        let tokens = names.map { name in
            NotificationCenter.default.addObserver(forName: name, object: nil, queue: nil) { note in
                notification(name, (note.userInfo?[AVAudioSessionInterruptionTypeKey] as? NSNumber)?.uintValue)
            }
        }
        let volume = AVAudioSession.sharedInstance().observe(\.outputVolume, options: [.new]) { _, _ in volumeChanged() }
        sourceCleanup = {
            for token in tokens { NotificationCenter.default.removeObserver(token) }
            volume.invalidate()
        }
    }
    private func stopOnMain() {
        started = false
        sourceCleanup?()
        sourceCleanup = nil
        cancelDeadlineSource?()
        armDeadlineSource = nil
        cancelDeadlineSource = nil
        deadlineDue = nil
        deadlineIdentity &+= 1
        _ = fence.advance(owner: nil)
        media = nil
        // A pending owner read still occupies its single slot until completion.
    }
    private func requestOnMain(invalidate: Bool = false) {
        guard started else { return }
        _ = fence.advance(owner: media?.token)
        if fence.revision == UInt32.max { publish(["status": "unavailable"], revision: fence.revision); return }
        if !foreground { publish(["status": "paused"], revision: fence.revision); return }
        if invalidate {
            publish(["status": "starting"], revision: fence.revision)
            _ = fence.advance(owner: media?.token)
        }
        guard !queued && !inFlight else { return }
        queued = true
        mainAsync { [self] in refresh() }
    }
    private func armDeadline() {
        if armDeadlineSource == nil {
            deadlineIdentity &+= 1
            let identity = deadlineIdentity
            let fired: () -> Void = { [weak self] in self?.deadlineFired(identity: identity) }
            #if KIKI_MEDIA_TESTS
            if let deadlineForTest {
                let source = deadlineForTest(fired)
                armDeadlineSource = source.arm
                cancelDeadlineSource = source.cancel
            } else { installDeadlineSource(fired) }
            #else
            installDeadlineSource(fired)
            #endif
        }
        deadlineDue = now() + 2
        armDeadlineSource?(2)
    }
    private func installDeadlineSource(_ fired: @escaping () -> Void) {
        let timer = DispatchSource.makeTimerSource(queue: .main)
        timer.setEventHandler(handler: fired)
        timer.schedule(deadline: .distantFuture)
        timer.resume()
        armDeadlineSource = { delay in
            timer.schedule(deadline: delay.map { .now() + $0 } ?? .distantFuture)
        }
        cancelDeadlineSource = { timer.cancel() }
    }
    private func disarmDeadline() {
        deadlineDue = nil
        armDeadlineSource?(nil)
    }
    private func deadlineFired(identity: UInt64) {
        // A queued tick from an earlier arm must not time out a newer read early.
        guard started && inFlight && identity == deadlineIdentity,
              let due = deadlineDue, now() >= due else { return }
        disarmDeadline()
        let current = fence.advance(owner: media?.token)
        publish(["status": "unavailable"], revision: current)
    }
    private func refresh() {
        queued = false
        guard started else { return }
        let revision = fence.revision
        guard foreground else { publish(["status": "paused"], revision: revision); return }
        guard let owner = media else {
            publish(["status": "current", "engine": "uninitialized"], revision: revision)
            return
        }
        inFlight = true
        armDeadline()
        ownerAsync(owner) { [weak self, weak owner] in
            let facts = owner?.observedEngineFacts()
            self?.mainAsync { [weak self, weak owner] in
                guard let self else { return }
                self.disarmDeadline()
                self.inFlight = false
                guard self.started else { return }
                guard let owner, let facts, self.media === owner,
                      self.fence.matches(revision, owner: owner.token) else {
                    self.requestOnMain()
                    return
                }
                self.publish(facts.fields, revision: revision,
                             capturedOwner: (owner, facts.generation, facts.retired))
            }
        }
    }
    private func systemFacts() -> [String: Any]? {
        #if KIKI_MEDIA_TESTS
        if let systemForTest { return systemForTest() }
        #endif
        let audio = AVAudioSession.sharedInstance()
        let route = audio.currentRoute
        let inputs = route.inputs.map { $0.portType.rawValue }
        let outputs = route.outputs.map { $0.portType.rawValue }
        let category = audio.category.rawValue
        let mode = audio.mode.rawValue
        let outputVolume = audio.outputVolume
        guard inputs.count <= 8 && outputs.count <= 8,
              (inputs + outputs + [category, mode]).allSatisfy({ !$0.isEmpty && $0.utf8.count <= 128 }) else { return nil }
        var facts: [String: Any] = ["observed_at_ms": Date().timeIntervalSince1970 * 1000,
            "input_routes": inputs, "output_routes": outputs, "category": category, "mode": mode]
        facts["output_volume"] = outputVolume.isFinite ? outputVolume : nil
        return facts
    }
    private func publicationCommitAllowed(revision: UInt32, current: Bool,
        capturedOwner: (owner: DeviceOwner, generation: UInt64, retired: Bool)?) -> Bool {
        guard started && fence.revision == revision else { return false }
        if current, let capturedOwner {
            guard media === capturedOwner.owner else { return false }
            // Pure owner state and ingress eligibility share the commit point.
            // Lock order is owner -> ingress; ingress never acquires owner locks.
            capturedOwner.owner.lock.lock()
            defer { capturedOwner.owner.lock.unlock() }
            guard capturedOwner.owner.generation == capturedOwner.generation,
                  capturedOwner.owner.fault == capturedOwner.retired else { return false }
            return publicationAllowed(clearing: false)
        }
        return publicationAllowed(clearing: !current)
    }
    private func publish(_ engine: [String: Any], revision: UInt32,
        capturedOwner: (owner: DeviceOwner, generation: UInt64, retired: Bool)? = nil) {
        let current = engine["status"] as? String == "current"
        guard started && fence.revision == revision && publicationAllowed(clearing: !current) else { return }
        var value: [String: Any] = ["sequence": revision, "status": engine["status"] ?? "unavailable"]
        let fields = ["observed_at_ms", "session", "input_routes", "output_routes", "output_volume", "category", "mode", "engine", "engine_running", "input_voice_processing", "output_voice_processing", "input_muted", "agc_enabled"]
        for field in fields { value[field] = NSNull() }
        if current {
            guard let facts = systemFacts() else { publish(["status": "unavailable"], revision: revision); return }
            value["session"] = session
            for (key, field) in facts { value[key] = field }
            for (key, field) in engine where key != "status" { value[key] = field }
        }
        let encoded = try? JSONSerialization.data(withJSONObject: value)
        let data = encoded.flatMap { $0.count <= 16_384 ? $0 : nil }
            ?? Data("{\"sequence\":\(revision),\"status\":\"unavailable\"}".utf8)
        #if KIKI_MEDIA_TESTS
        afterEncodingForTest?()
        #endif
        data.withUnsafeBytes { bytes in
            guard let base = bytes.bindMemory(to: UInt8.self).baseAddress else { return }
            // Final commit point, after every foreign getter and encoding step.
            // The eligibility lock is released before delivery: callbacks may
            // reenter ingress, and later invalidation is a subsequent observation.
            guard publicationCommitAllowed(revision: revision, current: current, capturedOwner: capturedOwner) else { return }
            forwardAudioStatus(base, UInt32(data.count))
        }
    }
}
@_cdecl("kiki_audio_status_start")
func startAudioStatus() { AudioStatusObserver.shared.start() }
@_cdecl("kiki_audio_status_stop")
func stopAudioStatus() { AudioStatusObserver.shared.stop() }

// A successful status alone is insufficient: some Simulator units leave the
// output scalar unwritten. Unknown must not become a fabricated false flag.
private func observedNativeBool(status: OSStatus, value: UInt32, bytes: UInt32) -> Bool? {
    guard status == noErr, bytes == UInt32(MemoryLayout<UInt32>.size), value <= 1 else { return nil }
    return value == 1
}

// One lazy IO graph owns both Voice Processing nodes. No input-to-output
// connection or muted-speech listener is installed. Construct only after media
// admission; preparation/Connect never creates an engine.
private final class VoiceGraph {
    let engine: AVAudioEngine
    let node: AVAudioPlayerNode
    let inputFormat: AVAudioFormat
    let observedInput: AVAudioInputNode?
    let observedOutput: AVAudioOutputNode?
    #if KIKI_MEDIA_TESTS
    // Explicit synthetic IO double: exercises owner lifecycle, NOT native DSP.
    var syntheticIO = false
    var syntheticMuted = true
    var rejectMute = false
    var syntheticTapPresent = false
    var syntheticRunning = false
    var syntheticPlaying = false
    var startForTest: (() throws -> Void)?
    #endif
    init(rate: Double, stage: (String) -> Void = { _ in }, configure: VoiceProcessingConfiguration = { try $0() }) throws {
        engine = AVAudioEngine()
        node = AVAudioPlayerNode()
        stage("input_node_begin")
        let input = engine.inputNode
        stage("enable_vp_begin")
        observedInput = input
        try configure { try input.setVoiceProcessingEnabled(true) } // Engine is still stopped.
        stage("enable_vp_complete")
        inputFormat = input.outputFormat(forBus: 0)
        stage("format_captured rate=\(inputFormat.sampleRate) channels=\(inputFormat.channelCount)")
        guard input.isVoiceProcessingEnabled && engine.outputNode.isVoiceProcessingEnabled,
              inputFormat.sampleRate > 0 && inputFormat.channelCount > 0 else {
            throw NSError(domain: "KikiVoiceProcessing", code: 1)
        }
        // Retain the node only after the unchanged VP setup/format guard.
        observedOutput = engine.outputNode
        engine.attach(node)
        engine.connect(node, to: engine.mainMixerNode,
                       format: AVAudioFormat(standardFormatWithSampleRate: rate, channels: 1)!)
        engine.connect(engine.mainMixerNode, to: engine.outputNode, format: inputFormat)
        guard engine.outputNode.inputFormat(forBus: 0).isEqual(inputFormat) else {
            throw NSError(domain: "KikiVoiceProcessing", code: 2)
        }
        stage("graph_connected")
    }
    #if KIKI_MEDIA_TESTS
    init(syntheticRate rate: Double, inputRate: Double = 44100) {
        syntheticIO = true
        observedInput = nil
        observedOutput = nil
        engine = AVAudioEngine()
        node = AVAudioPlayerNode()
        inputFormat = AVAudioFormat(standardFormatWithSampleRate: inputRate, channels: 1)!
        engine.attach(node)
        engine.connect(node, to: engine.mainMixerNode,
                       format: AVAudioFormat(standardFormatWithSampleRate: rate, channels: 1)!)
    }
    #endif
    var running: Bool {
        #if KIKI_MEDIA_TESTS
        if syntheticIO { return syntheticRunning }
        #endif
        return engine.isRunning
    }
    var playing: Bool {
        #if KIKI_MEDIA_TESTS
        if syntheticIO { return syntheticPlaying }
        #endif
        return node.isPlaying
    }
    func play() {
        #if KIKI_MEDIA_TESTS
        if syntheticIO { precondition(syntheticRunning); syntheticPlaying = true; return }
        #endif
        node.play()
    }
    func stopPlayback() {
        #if KIKI_MEDIA_TESTS
        if syntheticIO { syntheticPlaying = false; return }
        #endif
        node.stop()
    }
    private func stopEngine() {
        #if KIKI_MEDIA_TESTS
        if syntheticIO { syntheticRunning = false; return }
        #endif
        engine.stop()
    }
    func setMuted(_ muted: Bool) -> Bool {
        #if KIKI_MEDIA_TESTS
        if syntheticIO {
            if rejectMute { return false }
            syntheticMuted = muted
            return true
        }
        #endif
        engine.inputNode.isVoiceProcessingInputMuted = muted
        return engine.inputNode.isVoiceProcessingInputMuted == muted
    }
    func startMuted(stage: (String) -> Void = { _ in }) throws {
        #if KIKI_MEDIA_TESTS
        if let startForTest { try startForTest(); return }
        if syntheticIO {
            guard setMuted(true) else { throw NSError(domain: "KikiVoiceProcessing", code: 3) }
            syntheticRunning = true
            return // No SDK engine prepare/start or native IO in the double.
        }
        #endif
        stage("engine_prepare_begin")
        engine.prepare()
        stage("engine_prepared")
        // Some devices initialize the AU only on start. Ask before start as
        // well, then require verified native mute before tap installation/play.
        let beforeStartMuted = setMuted(true)
        stage("engine_start_begin muted_before_start=\(beforeStartMuted)")
        try engine.start()
        stage("engine_started")
        guard setMuted(true) else {
            stopEngine()
            throw NSError(domain: "KikiVoiceProcessing", code: 3)
        }
        #if KIKI_MEDIA_TESTS
        if syntheticIO { return }
        #endif
        stage("native_mute_verified")
        let liveInput = engine.inputNode.outputFormat(forBus: 0)
        let liveOutput = engine.outputNode.inputFormat(forBus: 0)
        stage("format_validate expected_rate=\(inputFormat.sampleRate) expected_channels=\(inputFormat.channelCount) input_rate=\(liveInput.sampleRate) input_channels=\(liveInput.channelCount) output_rate=\(liveOutput.sampleRate) output_channels=\(liveOutput.channelCount)")
        guard engine.inputNode.isVoiceProcessingEnabled && engine.outputNode.isVoiceProcessingEnabled,
              liveInput.isEqual(inputFormat),
              liveOutput.isEqual(inputFormat) else {
            stopEngine()
            throw NSError(domain: "KikiVoiceProcessing", code: 4)
        }
    }
    func installTap(_ callback: @escaping AVAudioNodeTapBlock) {
        #if KIKI_MEDIA_TESTS
        if syntheticIO { syntheticTapPresent = true; return }
        #endif
        engine.inputNode.installTap(onBus: 0, bufferSize: 1024, format: inputFormat, block: callback)
    }
    func removeTap() {
        #if KIKI_MEDIA_TESTS
        if syntheticIO {
            precondition(syntheticMuted || !running, "tap removed before native mute or fail-closed stop")
            syntheticTapPresent = false
            return
        }
        #endif
        engine.inputNode.removeTap(onBus: 0)
    }
    func observedFlag(_ property: AudioUnitPropertyID) -> Bool? {
        // Public audioUnit getter on the already retained IO node.
        guard let unit = observedInput?.audioUnit else { return nil }
        var value = UInt32.max
        var bytes = UInt32(MemoryLayout<UInt32>.size)
        // SDK: both VoiceIO flags are UInt32 in Global scope, whose sole
        // element is 0. Read only the unit retained by this admitted graph.
        let status = AudioUnitGetProperty(unit, property, kAudioUnitScope_Global, 0, &value, &bytes)
        return observedNativeBool(status: status, value: value, bytes: bytes)
    }
    func diagnostic() -> String {
        #if KIKI_MEDIA_TESTS
        if syntheticIO { return "vp_evidence=synthetic_io_double native_dsp_verified=false" }
        #endif
        return "vp_input_enabled=\(engine.inputNode.isVoiceProcessingEnabled) vp_output_enabled=\(engine.outputNode.isVoiceProcessingEnabled) vp_input_muted=\(engine.inputNode.isVoiceProcessingInputMuted) vp_agc_enabled=\(engine.inputNode.isVoiceProcessingAGCEnabled)"
    }
    func stop(removeTap: Bool) {
        // If native mute cannot be established, hardware stop is the fallback
        // cleanup action, never an unmuted output/capture fallback.
        if !setMuted(true) { stopEngine() }
        if removeTap { self.removeTap() }
        stopPlayback()
        stopEngine()
    }
}

private final class DeviceOwner {
    let lock = NSLock()
    let control = DispatchQueue(label: "com.kiki.ios-media-control")
    let controlKey = DispatchSpecificKey<Bool>()
    #if KIKI_MEDIA_TESTS
    var beforeOutputStart: (() -> Void)?
    var graphForTest: ((VoiceProcessingConfiguration) throws -> VoiceGraph)?
    var sessionFactsForTest: (() -> SessionFacts)?
    var retirementObserverForTest: AudioStatusObserver?
    var beforeRetirementStopForTest: (() -> Void)?
    var beforeRetirementObservationForTest: (() -> Void)?
    var retirementCleanupForTest: ((@escaping () -> Void) -> Void)?
    #endif
    var cleanupScheduled = false
    var tapInstalled = false
    let token: UInt64
    let rate: Double
    let frame: Int
    let inputCap: Int
    let outputCap: Int
    let rangeCap: Int
    var observers: [NSObjectProtocol] = []
    var initialSetupRoute: InitialSetupRoute?
    var initialPreparationAttempted = false
    var voiceProcessingSetup: VoiceProcessingSetup?
    var ready = false
    var generation: UInt64 = 1
    var captureEpoch: UInt64 = 1
    var nextInputSample: AVAudioFramePosition?
    var graph: VoiceGraph?
    var inputEngine: AVAudioEngine?
    var converter: AVAudioConverter?
    var outputEngine: AVAudioEngine?
    var player: AVAudioPlayerNode?
    var capturing = false
    var inputMuted = true
    var fault = false
    var samples: [Int16] = []
    var totalInput: UInt64 = 0
    var ranges: [Range] = []
    var queued: UInt64 = 0
    // Native retention bounds are independent of Rust polling and logical prefix.
    var retainedSamples: UInt64 { ranges.reduce(0) { $0 + $1.end - $1.start } }
    #if KIKI_MEDIA_TESTS
    var evidenced: UInt64 { ranges.filter { $0.completed }.reduce(0) { $0 + $1.end - $1.start } }
    #endif
    let wireFormat: AVAudioFormat

    init(token: UInt64, rate: UInt32, frame: UInt32, inputCap: UInt32,
         outputCap: UInt32, rangeCap: UInt32) {
        self.token = token
        self.rate = Double(rate)
        self.frame = Int(frame)
        self.inputCap = Int(inputCap)
        self.outputCap = Int(outputCap)
        self.rangeCap = Int(rangeCap)
        wireFormat = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: Double(rate),
                                  channels: 1, interleaved: false)!
        control.setSpecific(key: controlKey, value: true)
    }
    private static let diagnosticLogger = Logger(subsystem: "com.kiki.desktop", category: "native-media")
    // One bounded unified-log event per stage, outside realtime callbacks. Do
    // not route through Tauri's chunked stdout redirector. No PCM/names/UIDs.
    private func preparationLog(_ phase: String, since began: TimeInterval) {
        let elapsed = Int((ProcessInfo.processInfo.systemUptime - began) * 1_000)
        let line = "KIKI_MEDIA_PREPARE token=\(token) elapsed_ms=\(elapsed) \(phase)"
        Self.diagnosticLogger.notice("\(line, privacy: .public)")
    }
    // Read-only, bounded observations. Called only outside the owner lock, never
    // from a real-time callback, and never creates nodes or activates a session.
    private func sessionDiagnostic() -> String {
        let session = AVAudioSession.sharedInstance()
        let route = session.currentRoute
        let inputs = route.inputs.map { $0.portType.rawValue }.joined(separator: ",")
        let outputs = route.outputs.map { $0.portType.rawValue }.joined(separator: ",")
        let gainValid = session.isInputGainSettable
        let outputMuteValid = session.category != .playAndRecord || session.mode == .default
        return "wall_unix_ms=\(Int64(Date().timeIntervalSince1970 * 1_000)) category=\(session.category.rawValue) mode=\(session.mode.rawValue) options=\(session.categoryOptions.rawValue) sample_rate=\(session.sampleRate) input_channels=\(session.inputNumberOfChannels) output_channels=\(session.outputNumberOfChannels) input_count=\(route.inputs.count) output_count=\(route.outputs.count) input_types=\(inputs) output_types=\(outputs) output_volume_raw=\(session.outputVolume) output_muted_raw=\(session.isOutputMuted) output_muted_valid=\(outputMuteValid) input_muted_application=\(AVAudioApplication.shared.isInputMuted) input_gain_raw=\(session.inputGain) input_gain_valid=\(gainValid) other_audio_playing=\(session.isOtherAudioPlaying) secondary_silence_hint=\(session.secondaryAudioShouldBeSilencedHint)"
    }
    // Shared by the actual notification observer and the native regression harness.
    func consumeNotification(_ name: Notification.Name, route: RouteChangeFacts?, began: TimeInterval, routeReason: UInt? = nil, engine: AVAudioEngine? = nil) {
        lock.lock()
        let vpInitial = voiceProcessingSetup?.initial
        let preparation = initialSetupRoute
        if !fault, name == AVAudioSession.routeChangeNotification, let route,
           route.reason == AVAudioSession.RouteChangeReason.routeConfigurationChange.rawValue,
           var setup = voiceProcessingSetup, setup.generation == generation,
           setup.pending == nil, route.previous == setup.initial.route,
           route.current.matchesVoiceProcessingSetup(from: setup.initial) {
            setup.pending = route
            voiceProcessingSetup = setup
            lock.unlock()
            preparationLog("phase=vp_setup_route_pending", since: began)
            return // No readiness/media authority is granted by this callback.
        }
        if !fault, name == AVAudioSession.routeChangeNotification, let route,
           var setup = initialSetupRoute, setup.generation == generation,
           route.reason == AVAudioSession.RouteChangeReason.categoryChange.rawValue,
           route.previous == setup.initial.route, route.current.configuration == .desired {
            if let prepared = setup.prepared,
               route.current == prepared || route.current.matchesReactivatedInput(from: setup.initial, prepared: prepared) {
                initialSetupRoute = nil // Exactly one expected delayed setup event.
                lock.unlock()
                preparationLog("phase=initial_setup_route_consumed activation_input_shape_changed=\(route.current != prepared)", since: began)
                return
            } else if setup.prepared == nil && setup.pending == nil {
                // Configuration is still in flight. Only the final preparation
                // snapshot may validate this event; the callback admits nothing.
                setup.pending = route
                initialSetupRoute = setup
                lock.unlock()
                return
            }
        }
        let firstRetirement = !fault
        let engineSource = engine.map { graph?.engine === $0 ? "current_graph" : "unpublished_or_other_graph" } ?? "missing"
        lock.unlock()
        var cause: String?
        if firstRetirement {
            var context = name == AVAudioSession.routeChangeNotification
                ? " route_reason=\((routeReason ?? route?.reason).map(String.init) ?? "missing")" : ""
            if let route {
                context = " route_reason=\(route.reason.map(String.init) ?? "missing") previous_present=\(route.previous != nil) \(route.previous?.diagnostic("previous") ?? "") \(route.current.route.diagnostic("current")) category=\(route.current.configuration.category) mode=\(route.current.configuration.mode) input_available=\(route.current.inputAvailable)"
            }
            if let preparation, let route {
                let preparedMatch = preparation.prepared.map { $0 == route.current }.map(String.init) ?? "unavailable"
                context += " initial_previous_equal=\(route.previous == preparation.initial.route) initial_prepared_match=\(preparedMatch)"
                if let prepared = preparation.prepared {
                    context += " initial_readback_input_hardware_match=\(route.current.route.hasSameInputHardware(as: prepared.route)) initial_readback_output_match=\(route.current.route.outputs == prepared.route.outputs) initial_readback_rate_match=\(route.current.sampleRate == prepared.sampleRate) initial_readback_input_channels=\(route.current.inputChannels) prepared_input_channels=\(prepared.inputChannels) initial_readback_output_channels=\(route.current.outputChannels) prepared_output_channels=\(prepared.outputChannels)"
                }
            }
            if let initial = vpInitial, let route {
                context += " vp_previous_equal=\(route.previous == initial.route) vp_current_input_hardware_equal=\(route.current.route.hasSameInputHardware(as: initial.route)) vp_current_output_route_equal=\(route.current.route.outputs == initial.route.outputs)"
            }
            cause = "phase=notification_retire reason=\(name.rawValue) engine_source=\(engineSource)\(context)"
        }
        retire(cause: cause, since: began)
        signalRetired(token)
    }
    @discardableResult
    func commitPreparation(_ facts: SessionFacts, generation expectedGeneration: UInt64) -> Bool {
        lock.lock()
        guard !fault && generation == expectedGeneration else { lock.unlock(); return false }
        if var setup = initialSetupRoute {
            guard setup.generation == generation else { lock.unlock(); retire(); return false }
            if let pending = setup.pending {
                // A synchronous owned category notification may describe either
                // the original hardware, final hardware, or the same newly active
                // built-in input before the preparation readback has caught up.
                var configuring = setup.initial
                configuring.configuration = .desired
                guard pending.reason == AVAudioSession.RouteChangeReason.categoryChange.rawValue,
                      pending.previous == setup.initial.route,
                      pending.current.configuration == .desired,
                      facts.configuration == .desired,
                      pending.current == configuring || pending.current == facts ||
                      pending.current.matchesReactivatedInput(from: setup.initial, prepared: facts) else {
                    lock.unlock(); retire(); return false
                }
                initialSetupRoute = nil // Pending event consumes the same budget.
            } else {
                setup.prepared = facts
                initialSetupRoute = setup
            }
        }
        ready = facts.configuration == .desired && facts.inputAvailable && !facts.route.outputs.isEmpty
        if !ready { initialSetupRoute = nil }
        let result = ready
        lock.unlock()
        AudioStatusObserver.shared.changed()
        return result
    }
    // Source-owned arming used by the actual main-thread preparation path.
    func armInitialPreparation(_ initial: SessionFacts, generation expected: UInt64,
                               since began: TimeInterval = ProcessInfo.processInfo.systemUptime) -> Bool {
        lock.lock()
        guard !fault && !ready && !initialPreparationAttempted && generation == expected && expected == 1 && initialSetupRoute == nil else {
            lock.unlock(); return false
        }
        // The owned activation can emit categoryChange even if category/mode
        // already match. Keep the same one-event exact-fact preparation budget.
        initialPreparationAttempted = true
        initialSetupRoute = InitialSetupRoute(generation: expected, initial: initial, prepared: nil, pending: nil)
        lock.unlock()
        preparationLog("phase=initial_setup_armed category_change_required=\(initial.configuration != .desired)", since: began)
        return true
    }
    private func mayPrepare(generation expected: UInt64, authorized: () -> Bool) -> Bool {
        lock.lock()
        let current = !fault && generation == expected
        lock.unlock()
        guard current else { return false }
        guard authorized() else {
            retire()
            return false
        }
        return true
    }
    #if KIKI_MEDIA_TESTS
    var reachedPreparationForTest: (() -> Void)?
    #endif
    func prepare(authorized: @escaping () -> Bool,
                 schedule: (@escaping () -> Void) -> Void = { DispatchQueue.main.async(execute: $0) }) {
        let began = ProcessInfo.processInfo.systemUptime
        preparationLog("phase=queued", since: began)
        // Always asynchronous to main: neither Rust nor a callback waits for it.
        lock.lock()
        let preparingGeneration = generation
        lock.unlock()
        schedule { [weak self] in
            guard let self else { return }
            guard self.mayPrepare(generation: preparingGeneration, authorized: authorized) else {
                self.preparationLog("result=retired_before_prepare", since: began)
                return
            }
            #if KIKI_MEDIA_TESTS
            if let reachedPreparationForTest = self.reachedPreparationForTest {
                reachedPreparationForTest()
                return
            }
            #endif
            self.preparationLog("phase=main_enter active=\(UIApplication.shared.applicationState == .active) permission=\(AVAudioApplication.shared.recordPermission.rawValue)", since: began)
            let names: [Notification.Name] = [
                UIApplication.willResignActiveNotification,
                UIApplication.didEnterBackgroundNotification,
                UIScene.willDeactivateNotification,
                AVAudioSession.interruptionNotification,
                AVAudioSession.routeChangeNotification,
                AVAudioSession.mediaServicesWereResetNotification,
                .AVAudioEngineConfigurationChange
            ]
            self.observers = names.map { name in
                NotificationCenter.default.addObserver(forName: name, object: nil, queue: nil) { [weak self] notification in
                    guard let self else { return }
                    let reason = (notification.userInfo?[AVAudioSessionRouteChangeReasonKey] as? NSNumber)?.uintValue
                    self.lock.lock()
                    let categoryCandidate = !self.fault && self.initialSetupRoute?.generation == self.generation
                    let vpCandidate = !self.fault && self.voiceProcessingSetup?.generation == self.generation
                    self.lock.unlock()
                    let route: RouteChangeFacts?
                    if name == AVAudioSession.routeChangeNotification &&
                        ((categoryCandidate && reason == AVAudioSession.RouteChangeReason.categoryChange.rawValue) ||
                         (vpCandidate && reason == AVAudioSession.RouteChangeReason.routeConfigurationChange.rawValue)) {
                        let previous = notification.userInfo?[AVAudioSessionRouteChangePreviousRouteKey] as? AVAudioSessionRouteDescription
                        route = RouteChangeFacts(reason: reason,
                            previous: previous.map(RouteIdentity.init), current: SessionFacts.capture(AVAudioSession.sharedInstance()))
                    } else { route = nil }
                    // Noncandidate notifications fence before any foreign route getters.
                    self.consumeNotification(name, route: route, began: began, routeReason: reason, engine: notification.object as? AVAudioEngine)
                }
            }
            guard UIApplication.shared.applicationState == .active else {
                self.preparationLog("result=inactive", since: began)
                return
            }
            guard AVAudioApplication.shared.recordPermission == .granted else {
                self.preparationLog("result=permission_unavailable", since: began)
                guard self.mayPrepare(generation: preparingGeneration, authorized: authorized) else { return }
                AVAudioApplication.requestRecordPermission { _ in
                    // Permission completion alone grants no device/operation authority.
                }
                return
            }
            do {
                let session = AVAudioSession.sharedInstance()
                let initial = SessionFacts.capture(session)
                let changesConfiguration = initial.configuration != .desired
                guard self.armInitialPreparation(initial, generation: preparingGeneration, since: began),
                      self.mayPrepare(generation: preparingGeneration, authorized: authorized) else { return }
                if changesConfiguration {
                    self.preparationLog("phase=set_category", since: began)
                    try session.setCategory(.playAndRecord, mode: .voiceChat,
                                            options: [.defaultToSpeaker, .allowBluetoothHFP])
                }
                self.preparationLog("phase=set_active", since: began)
                guard self.mayPrepare(generation: preparingGeneration, authorized: authorized),
                      UIApplication.shared.applicationState == .active else { return }
                try session.setActive(true)
                AudioStatusObserver.shared.activated()
                // All foreign session/route getters precede our lock. Committing
                // the value snapshot rechecks the lifetime generation under lock.
                let prepared = SessionFacts.capture(session)
                guard self.mayPrepare(generation: preparingGeneration, authorized: authorized) else { return }
                let ready = self.commitPreparation(prepared, generation: preparingGeneration)
                self.preparationLog("result=session_configured ready=\(ready) input_available=\(prepared.inputAvailable) \(prepared.route.diagnostic("current"))", since: began)
                self.preparationLog("phase=session_observation stage=prepare \(self.sessionDiagnostic())", since: began)
            } catch {
                let failure = error as NSError
                self.preparationLog("result=session_error domain=\(failure.domain) code=\(failure.code)", since: began)
                self.retire()
            }
        }
    }
    func controlled<T>(_ work: () -> T) -> T {
        if DispatchQueue.getSpecific(key: controlKey) == true { return work() }
        return control.sync(execute: work)
    }
    func observedEngineFacts() -> (fields: [String: Any], generation: UInt64, retired: Bool) {
        lock.lock()
        let retired = fault
        let expected = generation
        let active = graph
        lock.unlock()
        if retired { return (["status": "current", "engine": "retired"], expected, retired) }
        guard let active else { return (["status": "current", "engine": "uninitialized"], expected, retired) }
        var facts: [String: Any] = ["status": "current", "engine": "initialized", "engine_running": active.engine.isRunning]
        if let input = active.observedInput, let output = active.observedOutput {
            facts["input_voice_processing"] = input.isVoiceProcessingEnabled
            facts["output_voice_processing"] = output.isVoiceProcessingEnabled
            if input.isVoiceProcessingEnabled {
                facts["input_muted"] = active.observedFlag(kAUVoiceIOProperty_MuteOutput)
                facts["agc_enabled"] = active.observedFlag(kAUVoiceIOProperty_VoiceProcessingEnableAGC)
            }
        }
        lock.lock()
        let current = !fault && generation == expected && graph === active
        lock.unlock()
        return (current ? facts : ["status": "current", "engine": "retired"], expected, retired)
    }
    func stopEngines() {
        defer { AudioStatusObserver.shared.changed() }
        lock.lock()
        let current = graph
        let input = inputEngine
        let output = outputEngine
        let node = player
        let removeTap = tapInstalled
        inputMuted = true
        tapInstalled = false
        graph = nil
        inputEngine = nil
        outputEngine = nil
        player = nil
        converter = nil
        samples.removeAll(keepingCapacity: false)
        if fault { ranges.removeAll { !$0.completed } }
        else { ranges.removeAll(keepingCapacity: false) }
        lock.unlock()
        if let current {
            current.stop(removeTap: removeTap)
            preparationLog("phase=graph_stopped engine_running=\(current.running)", since: ProcessInfo.processInfo.systemUptime)
        } else {
            // Existing deterministic ledger tests may own a standalone renderer.
            if removeTap { input?.inputNode.removeTap(onBus: 0) }
            input?.stop(); node?.stop(); output?.stop()
        }
    }
    private func setupSessionFacts() -> SessionFacts {
        #if KIKI_MEDIA_TESTS
        if let sessionFactsForTest { return sessionFactsForTest() }
        #endif
        return SessionFacts.capture(AVAudioSession.sharedInstance())
    }
    // No timer/grace period: arm immediately before the owned setter and close
    // synchronously after it, before engine prepare/start, tap or playback.
    private func configureVoiceProcessing(generation expected: UInt64, enable: () throws -> Void) throws {
        let initial = setupSessionFacts() // Foreign getters outside owner lock.
        lock.lock()
        let current = ready && !fault && generation == expected && graph == nil &&
            inputEngine == nil && outputEngine == nil && !capturing && voiceProcessingSetup == nil
        if current { voiceProcessingSetup = VoiceProcessingSetup(generation: expected, initial: initial) }
        lock.unlock()
        guard current else { throw NSError(domain: "KikiVoiceProcessing", code: 5) }
        do { try enable() }
        catch {
            lock.lock(); voiceProcessingSetup = nil; lock.unlock()
            throw error
        }
        lock.lock()
        let setup = voiceProcessingSetup
        voiceProcessingSetup = nil // Close before any post-setter foreign getter.
        lock.unlock()
        let final = setupSessionFacts()
        lock.lock()
        let valid = ready && !fault && generation == expected && setup?.generation == expected &&
            final.matchesVoiceProcessingSetup(from: initial) &&
            ((setup?.pending == nil && final == initial) ||
                (setup?.pending?.previous == initial.route && setup?.pending?.current == final))
        lock.unlock()
        preparationLog("phase=vp_setup_closed valid=\(valid) route_event=\(setup?.pending != nil) identity_equal=\(initial.route == final.route) input_hardware_equal=\(final.route.hasSameInputHardware(as: initial.route)) output_route_equal=\(initial.route.outputs == final.route.outputs) pending_final_equal=\(setup?.pending?.current == final) configuration_equal=\(initial.configuration == final.configuration) initial_rate=\(initial.sampleRate) final_rate=\(final.sampleRate) initial_input_channels=\(initial.inputChannels) final_input_channels=\(final.inputChannels) initial_output_channels=\(initial.outputChannels) final_output_channels=\(final.outputChannels)", since: ProcessInfo.processInfo.systemUptime)
        guard valid else { retire(); throw NSError(domain: "KikiVoiceProcessing", code: 5) }
    }
    // Control queue only. Foreign AV calls stay outside the callback lock;
    // publication rechecks the owner lifetime after potentially blocking setup.
    func admittedGraph(generation expected: UInt64) throws -> VoiceGraph? {
        lock.lock()
        let existing = graph
        lock.unlock()
        if let existing {
            guard existing.running else { retire(); return nil }
            return existing // Never restart a stopped graph under old authority.
        }
        let began = ProcessInfo.processInfo.systemUptime
        let stage: (String) -> Void = { [self] detail in preparationLog("phase=graph_stage stage=\(detail)", since: began) }
        stage("create_begin generation=\(expected)")
        let configure: VoiceProcessingConfiguration = { [self] enable in
            try configureVoiceProcessing(generation: expected, enable: enable)
        }
        let created: VoiceGraph
        #if KIKI_MEDIA_TESTS
        if let graphForTest { created = try graphForTest(configure) }
        else { created = try VoiceGraph(rate: rate, stage: stage, configure: configure) }
        #else
        created = try VoiceGraph(rate: rate, stage: stage, configure: configure)
        #endif
        lock.lock()
        let mayStart = ready && !fault && generation == expected
        lock.unlock()
        guard mayStart else { created.stop(removeTap: false); return nil }
        do { try created.startMuted(stage: stage) }
        catch {
            preparationLog("phase=vp_capability_failed \(created.diagnostic())", since: ProcessInfo.processInfo.systemUptime)
            created.stop(removeTap: false); throw error
        }
        lock.lock()
        let valid = ready && !fault && generation == expected
        let actualGeneration = generation
        let ownerReady = ready
        let ownerFault = fault
        if valid { graph = created }
        lock.unlock()
        guard valid else {
            stage("owner_revoked_before_graph_commit actual_generation=\(actualGeneration) ready=\(ownerReady) fault=\(ownerFault)")
            created.stop(removeTap: false); return nil
        }
        stage("graph_committed")
        return created
    }
    private func retirementObservationChanged() {
        #if KIKI_MEDIA_TESTS
        if let retirementObserverForTest { retirementObserverForTest.changed(); return }
        #endif
        AudioStatusObserver.shared.changed()
    }
    func retire(cause: String? = nil, since began: TimeInterval? = nil) {
        lock.lock()
        initialSetupRoute = nil
        voiceProcessingSetup = nil
        generation &+= 1 // Fence synchronously before any asynchronous cleanup.
        captureEpoch &+= 1
        ready = false
        fault = true
        capturing = false
        inputMuted = true
        let node = player
        let schedule = !cleanupScheduled
        cleanupScheduled = true
        lock.unlock()
        #if KIKI_MEDIA_TESTS
        beforeRetirementObservationForTest?()
        #endif
        // Commit observation invalidation with media revocation, before any
        // foreign stop/cleanup can block. Never hold the owner lock in ingress.
        retirementObservationChanged()
        if let cause { preparationLog(cause, since: began ?? ProcessInfo.processInfo.systemUptime) }
        #if KIKI_MEDIA_TESTS
        beforeRetirementStopForTest?()
        #endif
        node?.stop() // Silence immediately; queued completions are already fenced.
        // At most one cleanup block for this permanently retired owner. Never
        // wait for main or synchronously stop an engine from its notification.
        if schedule {
            #if KIKI_MEDIA_TESTS
            if let retirementCleanupForTest { retirementCleanupForTest { [self] in stopEngines() }; return }
            #endif
            control.async { [self] in stopEngines() }
        }
    }
    func beginCapture() -> Int32 { controlled { beginCaptureControlled() } }
    func beginCaptureControlled() -> Int32 {
        defer { AudioStatusObserver.shared.changed() }
        let began = ProcessInfo.processInfo.systemUptime
        lock.lock()
        initialSetupRoute = nil // Even failed media attempts close setup authority.
        guard ready && !fault && !capturing else { lock.unlock(); return -1 }
        let lifecycle = generation
        captureEpoch &+= 1
        let current = captureEpoch
        inputMuted = true
        nextInputSample = nil
        samples.removeAll(keepingCapacity: true)
        totalInput = 0
        lock.unlock()
        do {
            guard let active = try admittedGraph(generation: lifecycle), active.setMuted(true),
                  let conversion = AVAudioConverter(from: active.inputFormat, to: wireFormat) else {
                retire(); return -1
            }
            lock.lock()
            let valid = ready && !fault && generation == lifecycle && captureEpoch == current
            if valid {
                converter = conversion
                inputEngine = active.engine
                capturing = true
            }
            lock.unlock()
            guard valid else { return -1 }
            active.installTap { [weak self] buffer, time in
                self?.receiveCapture(buffer, time: time, conversion: conversion, epoch: current)
            }
            lock.lock(); tapInstalled = true; lock.unlock()
            // The tap exists only in this acknowledged capture window. Its
            // ingress fence remains closed until native unmute succeeds.
            guard active.setMuted(false) else { retire(); return -1 }
            lock.lock()
            let admitted = ready && !fault && generation == lifecycle && captureEpoch == current
            if admitted { inputMuted = false }
            lock.unlock()
            guard admitted else { _ = active.setMuted(true); return -1 }
            preparationLog("phase=capture_started capture_epoch=\(current) wall_unix_ms=\(Int64(Date().timeIntervalSince1970 * 1_000)) \(active.diagnostic())", since: began)
            return 0
        } catch {
            let error = error as NSError
            preparationLog("phase=vp_graph_failed domain=\(error.domain) code=\(error.code)", since: began)
            retire(); return -1
        }
    }
    @discardableResult
    func receiveCapture(_ buffer: AVAudioPCMBuffer, time: AVAudioTime,
                        conversion: AVAudioConverter, epoch: UInt64) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard ready && !fault && capturing && !inputMuted && captureEpoch == epoch else { return false }
        guard time.isSampleTimeValid else { return failCapture() }
        let count = AVAudioFramePosition(buffer.frameLength)
        let (next, overflow) = time.sampleTime.addingReportingOverflow(count)
        // A wire-contiguous stream must also have continuous device evidence.
        // Never turn a missing/overlapping callback into committed partial speech.
        let continuous = time.sampleRate.isFinite
            && time.sampleRate > 0 && time.sampleRate == conversion.inputFormat.sampleRate
            && buffer.format.isEqual(conversion.inputFormat)
            && count > 0 && count <= 8192 && buffer.frameLength <= buffer.frameCapacity
            && !overflow && (nextInputSample == nil || nextInputSample == time.sampleTime)
        // One retained converter keeps fractional/history state across callbacks.
        if !continuous || !convert(conversion, input: buffer, eof: false) {
            return failCapture()
        }
        nextInputSample = next
        return true
    }
    // Caller holds the device lock; the worker observes revoked readiness and
    // aborts the utterance instead of sending a successful partial release.
    func failCapture() -> Bool {
        fault = true
        ready = false
        generation &+= 1
        captureEpoch &+= 1
        capturing = false
        inputMuted = true
        // The worker observes revoked readiness and its cleanup publishes status;
        // the real-time callback itself creates no observation task or IPC.
        return false
    }
    // Called only under lock. Every conversion and retained sample allocation has
    // a finite bound. No task or WebView/Rust call is created by the audio callback.
    func convert(_ conversion: AVAudioConverter, input: AVAudioPCMBuffer?, eof: Bool) -> Bool {
        var supplied = false
        for _ in 0..<32 {
            guard let result = AVAudioPCMBuffer(pcmFormat: wireFormat, frameCapacity: 8192) else { return false }
            var error: NSError?
            let status = conversion.convert(to: result, error: &error) { _, state in
                if let input, !supplied {
                    supplied = true
                    state.pointee = .haveData
                    return input
                }
                state.pointee = eof ? .endOfStream : .noDataNow
                return nil
            }
            if error != nil || status == .error { return false }
            let count = Int(result.frameLength)
            guard count <= 8192, samples.count + count <= frame * 64,
                  totalInput + UInt64(count) <= UInt64(inputCap) else { return false }
            if count > 0 {
                guard let data = result.int16ChannelData else { return false }
                samples.append(contentsOf: UnsafeBufferPointer(start: data[0], count: count))
                totalInput += UInt64(count)
            }
            if status == .endOfStream || status == .inputRanDry { return true }
        }
        return false
    }
    func stopCapture() -> Int32 { controlled { stopCaptureControlled() } }
    func stopCaptureControlled() -> Int32 {
        defer { AudioStatusObserver.shared.changed() }
        lock.lock()
        // Fence app ingress before touching native mute/tap. EOF below flushes
        // only the converter history already admitted before this fence.
        captureEpoch &+= 1
        nextInputSample = nil
        capturing = false
        inputMuted = true
        let active = graph
        let engine = inputEngine
        inputEngine = nil
        let removeTap = tapInstalled
        tapInstalled = false
        // Keep the single graph warm for this operation. Native mute plus no
        // tap/ingress is distinct from stopping hardware; End/retirement stops it.
        lock.unlock()
        let muted = active?.setMuted(true) ?? true
        guard muted else {
            preparationLog("phase=capture_release_mute_failed", since: ProcessInfo.processInfo.systemUptime)
            active?.stop(removeTap: removeTap)
            retire(); return -1
        }
        preparationLog("phase=capture_release_muted tap_present=\(removeTap)", since: ProcessInfo.processInfo.systemUptime)
        if removeTap { active?.removeTap() }
        if active == nil { engine?.stop() }
        lock.lock()
        defer { lock.unlock() }
        guard ready && !fault, let conversion = converter else { return -1 }
        converter = nil
        if !convert(conversion, input: nil, eof: true) { ready = false; fault = true; return -1 }
        return 0
    }
    func beginOutput() -> Int32 { controlled { beginOutputControlled() } }
    func beginOutputControlled() -> Int32 {
        defer { AudioStatusObserver.shared.changed() }
        let began = ProcessInfo.processInfo.systemUptime
        lock.lock()
        initialSetupRoute = nil
        guard ready && !fault && outputEngine == nil else { lock.unlock(); return -1 }
        let lifecycle = generation
        lock.unlock()
        do {
            guard let active = try admittedGraph(generation: lifecycle) else { return -1 }
            lock.lock()
            let captureActive = capturing && !inputMuted
            lock.unlock()
            // Output-only use never installs a tap or opens app ingress. A
            // simultaneous acknowledged capture owns its existing unmute.
            guard captureActive || active.setMuted(true) else { retire(); return -1 }
            lock.lock()
            let valid = ready && !fault && generation == lifecycle
            if valid {
                outputEngine = active.engine
                player = active.node
                queued = 0
                ranges.removeAll(keepingCapacity: true)
            }
            lock.unlock()
            guard valid else { return -1 }
            #if KIKI_MEDIA_TESTS
            beforeOutputStart?()
            #endif
            lock.lock(); let current = ready && !fault && generation == lifecycle; lock.unlock()
            guard current else { return -1 }
            active.play()
            lock.lock(); let playingCurrent = ready && !fault && generation == lifecycle; lock.unlock()
            guard playingCurrent else { active.stopPlayback(); return -1 }
            preparationLog("phase=session_observation stage=output_start \(sessionDiagnostic()) \(active.diagnostic()) engine_running=\(active.running) player_playing=\(active.playing) player_volume=\(active.node.volume) mixer_volume=\(active.engine.mainMixerNode.outputVolume)", since: began)
            return 0
        } catch {
            let error = error as NSError
            preparationLog("phase=vp_graph_failed domain=\(error.domain) code=\(error.code)", since: began)
            retire(); return -1
        }
    }
    func enqueue(_ pcm: UnsafePointer<Int16>, count: Int, start: UInt64) -> Int32 {
        lock.lock()
        defer { lock.unlock() }
        guard ready && !fault, let node = player, count > 0 && count <= frame,
              start == queued,
              retainedSamples + UInt64(count) <= UInt64(outputCap), ranges.count < rangeCap else { return -1 }
        let format = AVAudioFormat(standardFormatWithSampleRate: rate, channels: 1)!
        guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(count)),
              let data = buffer.floatChannelData else { return -1 }
        buffer.frameLength = AVAudioFrameCount(count)
        for index in 0..<count { data[0][index] = Float(pcm[index]) / 32768 }
        // Buffer is native owned; the borrowed Rust PCM is never retained.
        guard let range = appendRange(count: count, start: start) else { return -1 }
        let current = generation
        node.scheduleBuffer(buffer, completionCallbackType: .dataPlayedBack) { [weak self, weak range] type in
            // The SDK also invokes typed completions on stop. Query player state
            // on the control queue, never from its completion callback thread.
            // At most rangeCap scheduled buffers can have pending completions.
            self?.control.async { [weak self, weak range] in
                guard let self, let range else { return }
                self.complete(range, generation: current, callbackType: type)
            }
        }
        return 0
    }
    // Caller holds lock. Bounds are checked again at this ownership boundary.
    func appendRange(count: Int, start: UInt64) -> Range? {
        guard ready && !fault && count > 0 && count <= frame,
              start == queued,
              retainedSamples + UInt64(count) <= UInt64(outputCap), ranges.count < rangeCap else { return nil }
        queued += UInt64(count)
        let range = Range(start: start, end: queued)
        ranges.append(range)
        return range
    }
    func complete(_ range: Range, generation current: UInt64,
                  callbackType: AVAudioPlayerNodeCompletionCallbackType) {
        let observedAt = mediaNow()
        lock.lock()
        defer { lock.unlock() }
        // Hardware configuration loss stops the engine before notifying observers.
        // Cancellation may carry dataPlayedBack too; neither callback type nor
        // an owner not yet retired is sufficient evidence of playback alone.
        guard ready && !fault && current == generation,
              callbackType == .dataPlayedBack,
              let engine = outputEngine, let node = player else { return }
        if let active = graph {
            guard active.engine === engine && active.node === node && active.running && active.playing else { return }
        } else {
            guard engine.isRunning && node.isPlaying else { return }
        }
        // A completion is an individual qualified event, not a played prefix.
        // Retain it until the Rust worker drains it; duplicates consume no space.
        guard ranges.contains(where: { $0 === range }), !range.completed else { return }
        range.completedAt = observedAt
    }
    func takeEvent(_ start: UnsafeMutablePointer<UInt64>, _ end: UnsafeMutablePointer<UInt64>, _ completedAt: UnsafeMutablePointer<UInt64>) -> Int32 {
        lock.lock(); defer { lock.unlock() }
        // Already qualified evidence remains conservative after retirement.
        if let index = ranges.firstIndex(where: { $0.completed }) {
            let range = ranges.remove(at: index)
            start.pointee = range.start
            end.pointee = range.end
            completedAt.pointee = range.completedAt!
            return 1
        }
        return ready && !fault ? 0 : -1
    }
    func stopOutput() -> Int32 { controlled { stopOutputControlled() } }
    func stopOutputControlled() -> Int32 {
        defer { AudioStatusObserver.shared.changed() }
        lock.lock()
        generation &+= 1 // Output callbacks have a separate fence from capture.
        let node = player
        let engine = outputEngine
        let active = graph
        let captureActive = capturing
        player = nil
        outputEngine = nil
        if !captureActive { inputMuted = true }
        ranges.removeAll(keepingCapacity: false)
        lock.unlock()
        if let active {
            active.stopPlayback()
            if !captureActive && !active.setMuted(true) {
                retire()
                active.stop(removeTap: false)
                return -1
            }
        } else { node?.stop(); engine?.stop() }
        return 0
    }
    deinit {
        for observer in observers { NotificationCenter.default.removeObserver(observer) }
        // No async self capture during teardown. If the last reference is a
        // queued cleanup, controlled executes directly on that queue.
        controlled { stopEngines() }
    }
}

private func owner(_ handle: UnsafeMutableRawPointer) -> DeviceOwner {
    Unmanaged<DeviceOwner>.fromOpaque(handle).takeUnretainedValue()
}
@_cdecl("kiki_media_create")
func create(_ token: UInt64, _ rate: UInt32, _ frame: UInt32, _ inputCap: UInt32,
            _ outputCap: UInt32, _ rangeCap: UInt32, _ requireAuthority: Bool) -> UnsafeMutableRawPointer {
    let media = DeviceOwner(token: token, rate: rate, frame: frame, inputCap: inputCap,
                            outputCap: outputCap, rangeCap: rangeCap)
    AudioStatusObserver.shared.attach(media)
    media.prepare(authorized: { !requireAuthority || preparationAuthorityIsCurrent(token) })
    return Unmanaged.passRetained(media).toOpaque()
}
@_cdecl("kiki_media_destroy")
func destroy(_ handle: UnsafeMutableRawPointer) {
    AudioStatusObserver.shared.detach(token: owner(handle).token)
    Unmanaged<DeviceOwner>.fromOpaque(handle).release()
}
@_cdecl("kiki_media_ready")
func ready(_ handle: UnsafeMutableRawPointer) -> Int32 {
    let media = owner(handle)
    media.lock.lock(); defer { media.lock.unlock() }
    return media.ready && !media.fault ? 1 : 0
}
@_cdecl("kiki_media_capture")
func capture(_ handle: UnsafeMutableRawPointer, _ start: Int32) -> Int32 {
    start == 1 ? owner(handle).beginCapture() : owner(handle).stopCapture()
}
@_cdecl("kiki_media_read")
func read(_ handle: UnsafeMutableRawPointer, _ target: UnsafeMutablePointer<Int16>, _ capacity: UInt32) -> Int32 {
    let media = owner(handle)
    media.lock.lock(); defer { media.lock.unlock() }
    guard media.ready && !media.fault && capacity <= media.frame else { return -1 }
    let count = min(Int(capacity), media.samples.count)
    for index in 0..<count { target[index] = media.samples[index] }
    media.samples.removeFirst(count)
    return Int32(count)
}
@_cdecl("kiki_media_output")
func output(_ handle: UnsafeMutableRawPointer) -> Int32 { owner(handle).beginOutput() }
@_cdecl("kiki_media_queue")
func queue(_ handle: UnsafeMutableRawPointer, _ pcm: UnsafePointer<Int16>, _ count: UInt32, _ start: UInt64) -> Int32 {
    owner(handle).enqueue(pcm, count: Int(count), start: start)
}
@_cdecl("kiki_media_event")
func event(_ handle: UnsafeMutableRawPointer, _ start: UnsafeMutablePointer<UInt64>, _ end: UnsafeMutablePointer<UInt64>, _ completedAt: UnsafeMutablePointer<UInt64>) -> Int32 {
    owner(handle).takeEvent(start, end, completedAt)
}
// The Rust worker uses this same clock for queue admission and delayed polling.
@_cdecl("kiki_media_now")
func mediaNow() -> UInt64 { DispatchTime.now().uptimeNanoseconds }
@_cdecl("kiki_media_stop_output")
func stopOutput(_ handle: UnsafeMutableRawPointer) -> Int32 { owner(handle).stopOutput() }
@_cdecl("kiki_media_end")
func end(_ handle: UnsafeMutableRawPointer) {
    let media = owner(handle)
    media.lock.lock()
    media.initialSetupRoute = nil
    media.voiceProcessingSetup = nil
    media.generation &+= 1
    media.captureEpoch &+= 1
    media.capturing = false
    media.inputMuted = true
    media.lock.unlock()
    media.controlled { media.stopEngines() }
}

#if KIKI_MEDIA_TESTS
// Executes production conversion, range admission, completion and native ABI
// checks with deterministic PCM. No microphone or acoustic proof is implied.
// Offline rendering supplies real engine/player state for ledger guards. SDK
// completion delivery uses realtime output only; neither fixture opens input.
private func runningTestOutput(_ media: DeviceOwner, offline: Bool = true) {
    let engine = AVAudioEngine()
    let node = AVAudioPlayerNode()
    let format = AVAudioFormat(standardFormatWithSampleRate: media.rate, channels: 1)!
    engine.attach(node)
    engine.connect(node, to: engine.mainMixerNode, format: format)
    if offline {
        try! engine.enableManualRenderingMode(.offline, format: format, maximumFrameCount: 480)
    }
    try! engine.start()
    node.play()
    media.outputEngine = engine
    media.player = node
}
func runMediaTests() {
    func make(_ cap: UInt32 = 480000, output: UInt32 = 48000, ranges: UInt32 = 256) -> DeviceOwner {
        let value = DeviceOwner(token: 1, rate: 24000, frame: 480, inputCap: cap, outputCap: output, rangeCap: ranges)
        value.ready = true
        value.graphForTest = { _ in VoiceGraph(syntheticRate: 24000) }
        return value
    }
    let previous = RouteIdentity(inputs: [], outputs: [.init(uid: "speaker", type: "Speaker", channels: 1)])
    let prepared = SessionFacts(route: RouteIdentity(inputs: [.init(uid: "mic", type: "MicrophoneBuiltIn", channels: 1)], outputs: previous.outputs),
        configuration: .desired, sampleRate: 48000, inputChannels: 1, outputChannels: 1, inputAvailable: true)
    let initialConfiguration = SessionConfiguration(category: AVAudioSession.Category.ambient.rawValue,
        mode: AVAudioSession.Mode.default.rawValue, options: 0)
    let initialFacts = SessionFacts(route: previous, configuration: initialConfiguration, sampleRate: 48000, inputChannels: 0, outputChannels: 1, inputAvailable: false)
    precondition(initialFacts.configuration != .desired, "fixture must require production category setup")
    let expected = RouteChangeFacts(reason: AVAudioSession.RouteChangeReason.categoryChange.rawValue, previous: previous, current: prepared)
    let delayedSetup = make()
    delayedSetup.initialSetupRoute = InitialSetupRoute(generation: delayedSetup.generation, initial: initialFacts, prepared: prepared, pending: nil)
    delayedSetup.consumeNotification(AVAudioSession.routeChangeNotification, route: expected, began: ProcessInfo.processInfo.systemUptime)
    precondition(delayedSetup.ready && !delayedSetup.fault, "owned delayed setup categoryChange retired ready owner")
    func setupOwner(prepared facts: SessionFacts? = prepared) -> DeviceOwner {
        let media = make()
        media.initialSetupRoute = InitialSetupRoute(generation: media.generation, initial: initialFacts, prepared: facts, pending: nil)
        return media
    }
    func routeEvent(_ media: DeviceOwner, _ event: RouteChangeFacts = expected) {
        media.consumeNotification(AVAudioSession.routeChangeNotification, route: event, began: ProcessInfo.processInfo.systemUptime)
    }
    routeEvent(delayedSetup)
    precondition(delayedSetup.fault && !delayedSetup.ready, "duplicate category notification survived")
    let pending = setupOwner(prepared: nil)
    pending.ready = false
    routeEvent(pending)
    precondition(!pending.ready && !pending.fault, "pre-ready callback admitted media or retired expected setup")
    precondition(pending.commitPreparation(prepared, generation: pending.generation))
    precondition(pending.initialSetupRoute == nil, "pending event did not consume initial exception")
    routeEvent(pending)
    precondition(pending.fault, "pre-ready exception survived consumption")
    let transition = setupOwner(prepared: nil)
    transition.ready = false
    var beforeActivation = expected
    beforeActivation.current = initialFacts
    // setCategory has completed, while activation has not yet added the input.
    beforeActivation.current.configuration = .desired
    precondition(beforeActivation.current != prepared, "transition must exercise the pre-activation comparison")
    routeEvent(transition, beforeActivation)
    precondition(transition.commitPreparation(prepared, generation: transition.generation), "owned pre-activation route could not complete")
    let invalidReasons: [UInt?] = [nil, 0, 1, 2, 4, 6, 7, 8, 99]
    for reason in invalidReasons {
        let media = setupOwner(prepared: nil)
        media.ready = false
        var event = expected
        event.reason = reason
        routeEvent(media, event)
        precondition(media.fault && !media.ready, "unexpected/missing route reason survived")
    }
    let changes: [(String, (inout SessionFacts) -> Void)] = [
        ("uid", { $0.route.inputs[0] = .init(uid: "other", type: "MicrophoneBuiltIn", channels: 1) }),
        ("type", { $0.route.outputs[0] = .init(uid: "speaker", type: "Headphones", channels: 1) }),
        ("port-channels", { $0.route.inputs[0] = .init(uid: "mic", type: "MicrophoneBuiltIn", channels: 2) }),
        ("sample-rate", { $0.sampleRate = 44100 }),
        ("input-channels", { $0.inputChannels = 2 }),
        ("output-channels", { $0.outputChannels = 2 }),
        ("category", { $0.configuration.category = "different" }),
        ("mode", { $0.configuration.mode = "different" }),
        ("options", { $0.configuration.options = 0 }),
        ("input-availability", { $0.inputAvailable = false })
    ]
    for (label, change) in changes {
        let media = setupOwner()
        var event = expected
        change(&event.current)
        routeEvent(media, event)
        precondition(media.fault && !media.ready, "changed \(label) survived initial exception")
        let inFlight = setupOwner(prepared: nil)
        inFlight.ready = false
        routeEvent(inFlight, event)
        precondition(!inFlight.commitPreparation(prepared, generation: inFlight.generation), "pending changed \(label) admitted setup")
        precondition(inFlight.fault, "pending mismatch did not retire")
    }
    for prior in [nil, prepared.route] as [RouteIdentity?] {
        let media = setupOwner()
        var event = expected
        event.previous = prior
        routeEvent(media, event)
        precondition(media.fault, "missing/mismatched previous route survived")
    }
    for attempt in ["capture", "output", "end", "retire", "stale", "unarmed"] {
        let media = setupOwner()
        let initialGeneration = media.generation
        switch attempt {
        case "capture":
            media.ready = false
            precondition(media.beginCapture() == -1)
            media.ready = true
        case "output":
            media.ready = false
            precondition(media.beginOutput() == -1)
            media.ready = true
        case "end": end(Unmanaged.passUnretained(media).toOpaque())
        case "retire": media.retire()
        case "stale": media.generation &+= 1
        default: media.initialSetupRoute = nil
        }
        routeEvent(media)
        precondition(media.fault && !media.ready, "exception survived \(attempt)")
        precondition(!media.commitPreparation(prepared, generation: initialGeneration), "stale preparation revived owner")
    }
    for name in [AVAudioSession.interruptionNotification, .AVAudioEngineConfigurationChange,
                 UIApplication.willResignActiveNotification, UIApplication.didEnterBackgroundNotification,
                 UIScene.willDeactivateNotification, AVAudioSession.mediaServicesWereResetNotification] {
        let media = setupOwner(prepared: nil)
        media.ready = false
        media.consumeNotification(name, route: nil, began: ProcessInfo.processInfo.systemUptime)
        precondition(media.fault, "non-route lifecycle event was ignored during setup")
    }
    print("PASS: owned initial category route once, pending setup commit, exact identity/config/format rejection, media/End/stale closure and lifecycle retirement")
    // Hardware reconfiguration stops the engine before its notification retires
    // our owner. Exercise that ordering with real framework state, not ready=false.
    let systemStopped = make()
    runningTestOutput(systemStopped)
    let unplayed = systemStopped.appendRange(count: 480, start: 0)!
    let stoppedGeneration = systemStopped.generation
    systemStopped.outputEngine!.stop()
    precondition(systemStopped.ready && !systemStopped.fault)
    systemStopped.complete(unplayed, generation: stoppedGeneration, callbackType: .dataPlayedBack)
    precondition(systemStopped.evidenced == 0 && !unplayed.completed,
                 "system-stop completion before notification advanced unplayed output")
    let cancelled = make()
    runningTestOutput(cancelled, offline: false)
    defer { cancelled.stopEngines() }
    precondition(cancelled.graph == nil && cancelled.outputEngine!.isRunning && cancelled.player!.isPlaying)
    let cancelledRange = cancelled.appendRange(count: 480, start: 0)!
    let cancelledGeneration = cancelled.generation
    let callbackFinished = DispatchSemaphore(value: 0)
    let cancellationBuffer = AVAudioPCMBuffer(pcmFormat: cancelled.player!.outputFormat(forBus: 0), frameCapacity: 480)!
    cancellationBuffer.frameLength = 480
    cancellationBuffer.floatChannelData![0].initialize(repeating: 0, count: 480)
    // Real framework cancellation can report the requested played-back type.
    // Keep the engine running so the player-state guard is exercised separately.
    cancelled.player!.scheduleBuffer(cancellationBuffer, completionCallbackType: .dataPlayedBack) { type in
        cancelled.control.async {
            precondition(type == .dataPlayedBack, "SDK cancellation callback type changed")
            cancelled.complete(cancelledRange, generation: cancelledGeneration, callbackType: type)
            callbackFinished.signal()
        }
    }
    cancelled.player!.stop()
    precondition(callbackFinished.wait(timeout: .now() + 3) == .success,
                 "framework did not deliver stop completion")
    precondition(cancelled.outputEngine!.isRunning && cancelled.ready && !cancelled.fault)
    precondition(cancelled.evidenced == 0 && !cancelledRange.completed,
                 "player-stop callback before notification advanced unplayed output")
    let live = make()
    runningTestOutput(live, offline: false)
    defer { live.stopEngines() }
    precondition(live.graph == nil && live.outputEngine!.isRunning && live.player!.isPlaying)
    let liveRange = live.appendRange(count: 480, start: 0)!
    let liveGeneration = live.generation
    let playedBack = DispatchSemaphore(value: 0)
    live.player!.scheduleBuffer(cancellationBuffer, completionCallbackType: .dataPlayedBack) { type in
        live.control.async {
            precondition(type == .dataPlayedBack, "SDK live callback type changed")
            live.complete(liveRange, generation: liveGeneration, callbackType: type)
            playedBack.signal()
        }
    }
    precondition(playedBack.wait(timeout: .now() + 3) == .success,
                 "framework did not deliver live played-back completion")
    precondition(live.evidenced == 480 && live.ranges.allSatisfy { $0.completed },
                 "framework live played-back completion failed to advance")
    let mistyped = make()
    runningTestOutput(mistyped)
    let consumed = mistyped.appendRange(count: 480, start: 0)!
    mistyped.complete(consumed, generation: mistyped.generation, callbackType: .dataConsumed)
    mistyped.complete(consumed, generation: mistyped.generation, callbackType: .dataRendered)
    precondition(mistyped.evidenced == 0 && !consumed.completed,
                 "non-played callback advanced output")
    mistyped.complete(consumed, generation: mistyped.generation, callbackType: .dataPlayedBack)
    precondition(mistyped.evidenced == 480 && mistyped.ranges.allSatisfy { $0.completed },
                 "live played-back completion failed to advance")
    func converted(_ chunks: [Int]) -> [Int16] {
        let media = make()
        let format = AVAudioFormat(standardFormatWithSampleRate: 44100, channels: 2)!
        let converter = AVAudioConverter(from: format, to: media.wireFormat)!
        var position = 0
        for count in chunks {
            let input = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(count))!
            input.frameLength = AVAudioFrameCount(count)
            for channel in 0..<2 { for index in 0..<count {
                input.floatChannelData![channel][index] = Float(sin(Double(position + index) * 0.03)) * 0.2
            } }
            precondition(media.convert(converter, input: input, eof: false))
            position += count
        }
        precondition(media.convert(converter, input: nil, eof: true))
        precondition(media.totalInput == UInt64(media.samples.count))
        return media.samples
    }
    let whole = converted([4410])
    let streaming = converted([1001, 777, 1100, 1532])
    precondition(!whole.isEmpty && whole == streaming, "converter history/tail differs")
    let overflow = make(10)
    let format = AVAudioFormat(standardFormatWithSampleRate: 24000, channels: 1)!
    let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 480)!
    buffer.frameLength = 480
    buffer.floatChannelData![0].initialize(repeating: 0, count: 480)
    precondition(!overflow.convert(AVAudioConverter(from: format, to: overflow.wireFormat)!, input: buffer, eof: false))
    precondition(overflow.samples.isEmpty, "overflow partially admitted PCM")
    let ledger = make(output: 960, ranges: 2)
    runningTestOutput(ledger)
    let first = ledger.appendRange(count: 480, start: 0)!
    let second = ledger.appendRange(count: 480, start: 480)!
    precondition(ledger.appendRange(count: 1, start: 960) == nil, "queue overflow admitted")
    precondition(ledger.appendRange(count: 1, start: 1) == nil, "discontinuity admitted")
    ledger.complete(second, generation: ledger.generation, callbackType: .dataPlayedBack)
    precondition(ledger.evidenced == 480 && !first.completed && second.completed, "reordered evidence lost")
    let qualifiedSecond = second.completedAt!
    ledger.complete(second, generation: ledger.generation, callbackType: .dataPlayedBack)
    precondition(second.completedAt == qualifiedSecond, "duplicate refreshed completion time")
    ledger.complete(first, generation: ledger.generation, callbackType: .dataPlayedBack)
    precondition(ledger.evidenced == 960 && ledger.ranges.allSatisfy { $0.completed })
    var eventStart: UInt64 = 0, eventEnd: UInt64 = 0, eventTime: UInt64 = 0
    precondition(ledger.takeEvent(&eventStart, &eventEnd, &eventTime) == 1 && eventStart == 0 && eventEnd == 480 && eventTime == first.completedAt!)
    precondition(ledger.takeEvent(&eventStart, &eventEnd, &eventTime) == 1 && eventStart == 480 && eventEnd == 960 && eventTime == qualifiedSecond)
    precondition(eventTime <= mediaNow(), "completion and polling clocks differ")
    let stale = ledger.appendRange(count: 480, start: 960)!
    let oldGeneration = ledger.generation
    precondition(ledger.stopOutput() == 0)
    runningTestOutput(ledger) // A live successor must not validate an old callback.
    ledger.complete(stale, generation: oldGeneration, callbackType: .dataPlayedBack)
    precondition(ledger.evidenced == 0 && ledger.ranges.isEmpty && !stale.completed,
                 "late stop completion advanced")
    let rangeBound = make(ranges: 1)
    _ = rangeBound.appendRange(count: 1, start: 0)!
    precondition(rangeBound.appendRange(count: 1, start: 1) == nil)
    let retired = make()
    let range = retired.appendRange(count: 100, start: 0)!
    let generation = retired.generation
    retired.retire()
    retired.complete(range, generation: generation, callbackType: .dataPlayedBack)
    precondition(!retired.ready && retired.evidenced == 0)
    let stalled = make()
    _ = stalled.appendRange(count: 480, start: 0)!
    let handle = Unmanaged.passUnretained(stalled).toOpaque()
    var start: UInt64 = 99, end: UInt64 = 99, completedAt: UInt64 = 99
    precondition(event(handle, &start, &end, &completedAt) == 0 && start == 99 && end == 99 && completedAt == 99)
    var pcm: Int16 = 0
    precondition(read(handle, &pcm, 481) == -1)
    let preparing = make()
    let entered = DispatchSemaphore(value: 0)
    let resume = DispatchSemaphore(value: 0)
    let finished = DispatchSemaphore(value: 0)
    preparing.beforeOutputStart = { entered.signal(); resume.wait() }
    DispatchQueue.global().async {
        precondition(preparing.beginOutput() == -1, "retired setup was admitted")
        finished.signal()
    }
    precondition(entered.wait(timeout: .now() + 3) == .success)
    preparing.retire() // Must not wait for the blocked control queue.
    resume.signal()
    precondition(finished.wait(timeout: .now() + 3) == .success)
    preparing.controlled {} // Drain the single bounded cleanup.
    precondition(!preparing.ready && preparing.player == nil && preparing.outputEngine == nil)
    print("PASS: system-stop/player-stop completion before notification, typed live completion, native setup-retirement race, converter continuity/tail, cumulative cap, bounded samples/ranges, bounded qualified events, late callback and retirement")
}
private var audioStatusSinkForTest: (([String: Any]) -> Void)?
func captureAudioStatusForTest(_ bytes: UnsafePointer<UInt8>, _ length: UInt32) {
    precondition(length <= 16_384)
    let data = Data(bytes: bytes, count: Int(length))
    let value = try! JSONSerialization.jsonObject(with: data) as! [String: Any]
    audioStatusSinkForTest?(value)
}

// Manual queues and metadata sources substitute only SDK scheduling/registration.
// All ingress reduction, snapshot orchestration and encoded publications are real.
private final class AudioStatusObserverHarness {
    final class Timer {
        let fired: () -> Void
        var due: TimeInterval?
        var cancelled = false
        init(_ fired: @escaping () -> Void) { self.fired = fired }
    }
    let observer = AudioStatusObserver()
    var main: [() -> Void] = []
    var owners: [() -> Void] = []
    var timers: [Timer] = []
    var values: [[String: Any]] = []
    var notification: ((Notification.Name, UInt?) -> Void)?
    var volumeChanged: (() -> Void)?
    var registrations = 0
    var clock: TimeInterval = 0
    var outputVolume = 0.5
    var systemUnavailable = false
    var duringSystemRead: (() -> Void)?
    init() {
        observer.mainForTest = { [unowned self] in main.append($0) }
        observer.ownerForTest = { [unowned self] _, work in owners.append(work) }
        observer.nowForTest = { [unowned self] in clock }
        observer.foregroundForTest = { true }
        observer.systemForTest = { [unowned self] in
            let invalidation = duringSystemRead
            duringSystemRead = nil
            invalidation?()
            if systemUnavailable { return nil }
            return ["observed_at_ms": 1000 + clock, "input_routes": [], "output_routes": ["Speaker"], "output_volume": outputVolume, "category": "SoloAmbient", "mode": "Default"]
        }
        observer.sourcesForTest = { [unowned self] note, volume in
            notification = note
            volumeChanged = volume
            registrations += 2 // Notification source and KVO source.
            return { [weak self] in self?.registrations -= 2 }
        }
        observer.deadlineForTest = { [unowned self] fired in
            let timer = Timer(fired)
            timers.append(timer)
            return (arm: { [unowned self] delay in timer.due = delay.map { clock + $0 } },
                    cancel: { timer.cancelled = true; timer.due = nil })
        }
        audioStatusSinkForTest = { [weak self] in self?.values.append($0) }
        observer.start()
        drainMain()
        precondition(values.last?["engine"] as? String == "uninitialized")
    }
    func drainMain() {
        var count = 0
        while !main.isEmpty {
            count += 1
            precondition(count <= 100, "observer scheduled an unbounded main retry loop")
            main.removeFirst()()
        }
    }
    func readOwner() { precondition(owners.count == 1); owners.removeFirst()() }
    func finish() {
        observer.stop()
        drainMain()
        precondition(registrations == 0 && timers.allSatisfy { $0.cancelled })
        let revisions = values.map { ($0["sequence"] as! NSNumber).uint32Value }
        precondition(zip(revisions, revisions.dropFirst()).allSatisfy { $0 < $1 }, "encoded observer revisions are not strictly increasing")
        audioStatusSinkForTest = nil
    }
}

func runAudioStatusRetirementTests(beforeObservation: Bool = false) {
    let h = AudioStatusObserverHarness()
    let owner = DeviceOwner(token: 995, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
    owner.ready = true
    owner.retirementObserverForTest = h.observer
    var cleanup: [() -> Void] = []
    owner.retirementCleanupForTest = { cleanup.append($0) }
    h.observer.attach(owner); h.drainMain(); h.readOwner(); h.drainMain()
    h.observer.changed(); h.drainMain(); h.readOwner() // Old facts captured, completion pending.
    let generation = owner.generation
    let enteredStop = DispatchSemaphore(value: 0)
    let releaseStop = DispatchSemaphore(value: 0)
    let returned = DispatchSemaphore(value: 0)
    let hold: () -> Void = { enteredStop.signal(); releaseStop.wait() }
    if beforeObservation { owner.beforeRetirementObservationForTest = hold }
    else { owner.beforeRetirementStopForTest = hold }
    DispatchQueue.global().async {
        owner.retire() // Actual producer, not a surrogate fault + changed pair.
        returned.signal()
    }
    precondition(enteredStop.wait(timeout: .now() + 3) == .success)
    owner.lock.lock()
    let revoked = owner.fault && !owner.ready && !owner.capturing && owner.generation != generation
    owner.lock.unlock()
    let mark = h.values.count
    h.drainMain() // Attempt to publish the previously captured CURRENT during cleanup.
    let publishedOldCurrent = h.values.dropFirst(mark).contains { $0["status"] as? String == "current" }
    let cleanupStillHeld = returned.wait(timeout: .now()) == .timedOut
    releaseStop.signal()
    precondition(returned.wait(timeout: .now() + 3) == .success)
    precondition(revoked && cleanupStillHeld, "retirement did not revoke media before the held foreign stop")
    precondition(!publishedOldCurrent, "actual retire forwarded captured CURRENT at held \(beforeObservation ? "pre-signal" : "foreign-stop") boundary")
    precondition(cleanup.count == 1)
    owner.beforeRetirementStopForTest = nil
    owner.beforeRetirementObservationForTest = nil
    owner.retire()
    precondition(cleanup.count == 1, "retirement scheduled more than one cleanup")
    cleanup.removeFirst()()
    owner.retirementCleanupForTest = nil
    h.drainMain()
    var reads = 0
    while !h.owners.isEmpty {
        reads += 1
        precondition(reads <= 3)
        h.readOwner(); h.drainMain()
    }
    precondition(h.values.last?["engine"] as? String == "retired")
    precondition(owner.graph == nil && !owner.tapInstalled && owner.converter == nil && owner.samples.isEmpty)
    h.finish()
    owner.retirementObserverForTest = nil
    print("PASS: actual retire at held \(beforeObservation ? "pre-signal" : "foreign-stop") boundary; revoked generation denies old CURRENT, one cleanup, retired recovery; no audio")
}

func runAudioStatusCommitTests(afterEncoding: Bool = false) {
    for action in ["detach", "retire", "interruption", "stop"] {
        let h = AudioStatusObserverHarness()
        let owner = DeviceOwner(token: 994, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
        owner.retirementObserverForTest = h.observer
        owner.retirementCleanupForTest = { $0() }
        h.observer.attach(owner); h.drainMain(); h.readOwner(); h.drainMain()
        h.observer.changed(); h.drainMain(); h.readOwner()
        var invalidatedAt: Int?
        let invalidate: () -> Void = {
            invalidatedAt = h.values.count
            switch action {
            case "detach": h.observer.detach(token: owner.token)
            case "retire": owner.retire()
            case "interruption": h.notification?(AVAudioSession.interruptionNotification, AVAudioSession.InterruptionType.began.rawValue)
            default: h.observer.stop()
            }
        }
        if afterEncoding {
            h.observer.afterEncodingForTest = {
                h.observer.afterEncodingForTest = nil
                invalidate()
            }
        } else { h.duringSystemRead = invalidate }
        h.drainMain()
        guard let mark = invalidatedAt else { preconditionFailure("commit seam was not exercised") }
        precondition(h.values.count == mark || h.values[mark]["status"] as? String != "current",
                     "stale CURRENT forwarded after \(action) during \(afterEncoding ? "encoding" : "system read")")
        if !h.owners.isEmpty { h.readOwner(); h.drainMain() }
        switch action {
        case "retire": precondition(h.values.last?["engine"] as? String == "retired")
        case "interruption": precondition(h.values.last?["session"] as? String == "interrupted")
        case "detach": precondition(h.values.last?["engine"] as? String == "uninitialized")
        default: precondition(h.registrations == 0)
        }
        h.finish()
    }
    if !afterEncoding {
        // Both final eligibility locks must be released before the ABI receiver:
        // delivery is allowed to synchronously invalidate observation itself.
        let h = AudioStatusObserverHarness()
        let receiverOwner = DeviceOwner(token: 996, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
        receiverOwner.retirementObserverForTest = h.observer
        receiverOwner.retirementCleanupForTest = { $0() }
        h.observer.attach(receiverOwner); h.drainMain(); h.readOwner(); h.drainMain()
        let receive = audioStatusSinkForTest
        var stopped = false
        audioStatusSinkForTest = { value in
            receive?(value)
            if !stopped {
                stopped = true
                receiverOwner.retire() // Must be able to acquire the owner lock too.
                h.observer.stop()
            }
        }
        h.observer.changed(); h.drainMain(); h.readOwner(); h.drainMain()
        precondition(stopped && h.registrations == 0 && h.main.isEmpty)
        h.finish()
    }
    print("PASS: final publication commit after \(afterEncoding ? "encoding" : "system read"), detach/retire/interruption/stop invalidation; no audio")
    if !afterEncoding { print("PASS: synchronous actual retirement callback with owner/ingress locks released; no audio") }
}

func runAudioStatusObserverTests() {
    // A blocked main consumer retains one ingress drain, not one block/event.
    do {
        let h = AudioStatusObserverHarness()
        let before = h.values.count
        for index in 0..<1000 {
            h.outputVolume = Double(index) / 1000
            h.observer.changed()
            h.volumeChanged?()
        }
        precondition(h.main.count == 1, "blocked main retained one task per burst event instead of one ingress drain")
        precondition(h.values.count == before)
        h.drainMain()
        precondition(h.values.last?["output_volume"] as? Double == 0.999)
        // A return-to-active event cannot erase an earlier critical invalidation.
        let mark = h.values.count
        h.notification?(UIApplication.willResignActiveNotification, nil)
        h.notification?(AVAudioSession.interruptionNotification, AVAudioSession.InterruptionType.began.rawValue)
        h.notification?(AVAudioSession.mediaServicesWereResetNotification, nil)
        h.notification?(UIApplication.didBecomeActiveNotification, nil)
        precondition(h.main.count == 1)
        h.drainMain()
        precondition(h.values[mark]["status"] as? String == "starting")
        precondition(h.values[mark]["engine"] is NSNull)
        precondition(h.values.last?["session"] as? String == "unknown")
        h.notification?(UIApplication.didEnterBackgroundNotification, nil)
        h.drainMain()
        precondition(h.values.last?["status"] as? String == "paused")
        h.notification?(UIApplication.didBecomeActiveNotification, nil)
        h.drainMain()
        h.systemUnavailable = true
        h.volumeChanged?(); h.drainMain()
        precondition(h.values.last?["status"] as? String == "unavailable")
        precondition(h.values.last?["output_volume"] is NSNull)
        h.systemUnavailable = false
        h.volumeChanged?(); h.drainMain()
        precondition(h.values.last?["status"] as? String == "current")
        let oldVolume = h.volumeChanged!
        h.notification?(UIApplication.willResignActiveNotification, nil)
        h.observer.stop(); h.observer.start() // One blocked-consumer lifetime change.
        h.drainMain()
        precondition(h.registrations == 2 && h.values.last?["status"] as? String == "current")
        oldVolume()
        precondition(h.main.isEmpty, "old-lifetime KVO callback entered the new observer")
        h.finish()
    }
    print("PASS: actual observer blocked ingress burst, latest facts, sticky lifecycle/reset invalidation and metadata failure recovery")

    do {
        let h = AudioStatusObserverHarness()
        let old = DeviceOwner(token: 991, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
        let next = DeviceOwner(token: 992, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
        h.observer.attach(old); h.drainMain()
        old.fault = true
        h.readOwner() // Captured retired old-owner facts; completion is pending.
        h.observer.attach(next)
        h.observer.detach(token: old.token) // Must not erase the pending new owner.
        let mark = h.values.count
        h.drainMain()
        precondition(h.owners.count == 1)
        precondition(!h.values.dropFirst(mark).contains { $0["engine"] as? String == "retired" })
        h.readOwner(); h.drainMain()
        precondition(h.values.last?["engine"] as? String == "uninitialized")
        h.observer.changed(); h.drainMain(); h.readOwner()
        next.fault = true
        h.observer.changed() // Completion is ahead of this drain in the main queue.
        let retiredMark = h.values.count
        h.drainMain()
        precondition(h.values.count == retiredMark, "pending retirement allowed captured prior facts to publish")
        h.readOwner(); h.drainMain()
        precondition(h.values.last?["engine"] as? String == "retired")
        h.observer.changed(); h.drainMain(); h.readOwner()
        h.observer.detach(token: next.token)
        let detachedMark = h.values.count
        h.drainMain()
        precondition(!h.values.dropFirst(detachedMark).contains { $0["engine"] as? String == "retired" })
        precondition(h.values.last?["engine"] as? String == "uninitialized")
        h.finish()
    }
    print("PASS: pending snapshots cannot publish detached, superseded or retired owner facts")

    do {
        let h = AudioStatusObserverHarness()
        let owner = DeviceOwner(token: 993, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
        h.observer.attach(owner); h.drainMain()
        let timer = h.timers[0]
        precondition(timer.due == 2)
        h.readOwner(); h.drainMain()
        precondition(timer.due == nil)
        // Rapid successful reads rearm one source, not N cancelled deadline jobs.
        for _ in 0..<100 {
            h.observer.changed(); h.drainMain(); h.readOwner(); h.drainMain()
        }
        precondition(h.timers.count == 1, "successful snapshots accumulated deadline sources")
        h.clock = 1
        h.observer.changed(); h.drainMain()
        precondition(timer.due == 3)
        let mark = h.values.count
        h.clock = 2; timer.fired() // A queued tick from the earlier arm.
        precondition(h.values.count == mark, "old timer tick expired the new read early")
        h.volumeChanged?() // Dirty ingress must not swallow timeout invalidation.
        h.clock = 3; timer.fired()
        precondition(h.values.last?["status"] as? String == "unavailable")
        precondition(h.values.last?["engine"] is NSNull)
        precondition(h.owners.count == 1 && timer.due == nil)
        h.drainMain()
        h.readOwner(); h.drainMain() // Late completion is stale and requests current facts.
        precondition(h.owners.count == 1 && h.timers.count == 1)
        h.readOwner(); h.drainMain()
        precondition(h.values.last?["status"] as? String == "current")
        // Stop while owner work is pending; SDK cleanup and late work are fenced.
        h.observer.changed(); h.drainMain()
        let staleNotification = h.notification!
        let staleVolume = h.volumeChanged!
        h.observer.stop()
        for _ in 0..<1000 { staleVolume(); staleNotification(UIApplication.didBecomeActiveNotification, nil) }
        precondition(h.main.count == 1)
        h.drainMain()
        precondition(h.registrations == 0 && timer.cancelled)
        let stoppedMark = h.values.count
        staleVolume(); timer.fired()
        precondition(h.main.isEmpty && h.values.count == stoppedMark)
        h.readOwner(); h.drainMain()
        precondition(h.values.count == stoppedMark)
        // New lifetime: an old cancelled source's already queued callback is inert.
        h.observer.start(); h.observer.attach(owner); h.drainMain()
        precondition(h.registrations == 2 && h.timers.count == 2)
        let restartedMark = h.values.count
        h.clock = 100; timer.fired(); staleVolume()
        precondition(h.main.isEmpty && h.values.count == restartedMark)
        h.timers.last!.fired()
        precondition(h.values.last?["status"] as? String == "unavailable")
        h.readOwner(); h.drainMain()
        h.readOwner(); h.drainMain()
        precondition(h.values.last?["status"] as? String == "current")
        precondition(owner.graph == nil && !owner.tapInstalled && owner.converter == nil && owner.samples.isEmpty)
        h.finish()
    }
    print("PASS: one reusable deadline, old-arm/lifetime tick fences, timeout/late completion recovery and notification/KVO cleanup; no audio")
}

func runAudioStatusTests() {
    precondition(observedNativeBool(status: noErr, value: 0, bytes: 4) == false)
    precondition(observedNativeBool(status: noErr, value: 1, bytes: 4) == true)
    precondition(observedNativeBool(status: noErr, value: UInt32.max, bytes: 4) == nil)
    precondition(observedNativeBool(status: -66631, value: 0, bytes: 4) == nil)
    precondition(observedNativeBool(status: noErr, value: 0, bytes: 0) == nil)
    var encodedFlags: [String: Any] = [:]
    encodedFlags["known_false"] = observedNativeBool(status: noErr, value: 0, bytes: 4)
    encodedFlags["unknown"] = observedNativeBool(status: noErr, value: UInt32.max, bytes: 4)
    let encoded = try! JSONSerialization.data(withJSONObject: encodedFlags)
    let decoded = try! JSONSerialization.jsonObject(with: encoded) as! [String: Any]
    precondition(decoded["known_false"] as? Bool == false && decoded["unknown"] == nil)
    let media = DeviceOwner(token: 990, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
    let initial = media.controlled { media.observedEngineFacts() }
    precondition(initial.fields["engine"] as? String == "uninitialized")
    precondition(initial.fields["engine_running"] == nil && initial.fields["input_muted"] == nil)
    precondition(media.graph == nil && media.inputEngine == nil && media.outputEngine == nil)
    precondition(!media.tapInstalled && media.converter == nil && media.samples.isEmpty)
    media.fault = true
    let retired = media.controlled { media.observedEngineFacts() }
    precondition(retired.fields["engine"] as? String == "retired" && retired.fields["input_voice_processing"] == nil)
    var fence = AudioObservationFence()
    let old = fence.advance(owner: 1)
    let current = fence.advance(owner: 2)
    precondition(!fence.matches(old, owner: 1) && !fence.matches(current, owner: 1))
    precondition(fence.matches(current, owner: 2))
    _ = fence.advance(owner: nil)
    precondition(!fence.matches(current, owner: 2))
    print("PASS: passive uninitialized/retired metadata, no graph/tap/converter/PCM, stale-owner/revision and detach fences (no audio)")
}

// Production owner paths with an explicit native-IO double. No native DSP or
// microphone/acoustic success is implied by these lifecycle assertions.
func runRevokedGraphStartRegression() {
    let media = DeviceOwner(token: 911, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
    media.ready = true
    var started = false
    media.graphForTest = { _ in
        let graph = VoiceGraph(syntheticRate: 24000)
        graph.startForTest = { started = true }
        media.consumeNotification(.AVAudioEngineConfigurationChange, route: nil, began: ProcessInfo.processInfo.systemUptime)
        return graph
    }
    let admitted = media.controlled { try? media.admittedGraph(generation: media.generation) }
    precondition(admitted == nil && media.fault)
    precondition(!started, "known retired owner still started its first IO graph")
    media.controlled {}
    media.graphForTest = nil
    print("PASS: known retired graph cannot start; synthetic starter only, no IO")
}

func runEndDuringGraphSetupRegression() {
    let media = DeviceOwner(token: 912, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
    media.ready = true
    let entered = DispatchSemaphore(value: 0)
    let release = DispatchSemaphore(value: 0)
    let returned = DispatchSemaphore(value: 0)
    let ended = DispatchSemaphore(value: 0)
    media.graphForTest = { _ in
        entered.signal(); release.wait()
        throw NSError(domain: "TestStopsBeforeIO", code: 1)
    }
    DispatchQueue.global().async {
        _ = media.controlled { try? media.admittedGraph(generation: 1) }
        returned.signal()
    }
    precondition(entered.wait(timeout: .now() + 3) == .success)
    DispatchQueue.global().async { end(Unmanaged.passUnretained(media).toOpaque()); ended.signal() }
    let deadline = ProcessInfo.processInfo.systemUptime + 1
    var revoked = false
    while ProcessInfo.processInfo.systemUptime < deadline {
        media.lock.lock(); revoked = media.generation != 1; media.lock.unlock()
        if revoked { break }
        Thread.sleep(forTimeInterval: 0.001)
    }
    release.signal()
    precondition(returned.wait(timeout: .now() + 3) == .success)
    precondition(ended.wait(timeout: .now() + 3) == .success)
    precondition(revoked, "End waited for foreign graph setup before revoking admission")
    precondition(media.graph == nil && !media.tapInstalled && media.samples.isEmpty)
    print("PASS: actual End revokes setup before waiting for control cleanup; no IO")
}

func runVoiceSetupNotificationRegression() {
    let route = RouteIdentity(inputs: [.init(uid: "test-input", type: "MicrophoneBuiltIn", channels: 1)],
                              outputs: [.init(uid: "test-output", type: "Speaker", channels: 2)])
    let facts = SessionFacts(route: route, configuration: .desired, sampleRate: 48000,
                             inputChannels: 1, outputChannels: 2, inputAvailable: true)
    let reason = AVAudioSession.RouteChangeReason.routeConfigurationChange.rawValue
    let validCases = ["valid", "no_event", "owned_raw_shape", "owned_raw_shape_other"]
    let invalid = ["previous", "identity", "empty_uid", "input_type", "cardinality", "output_route", "output_channels", "unavailable", "zero_input_channels", "unknown_input_shape", "configuration", "rate", "current_final_shape_mismatch", "missing", "missing_event_shape", "duplicate", "foreign_reason", "unknown_reason", "engine", "interruption", "background", "reset", "end", "late", "final_change", "getter_retirement", "late_final_read"]
    for scenario in validCases + invalid {
        var settled = facts
        switch scenario {
        case "owned_raw_shape", "owned_raw_shape_other", "missing_event_shape":
            let rawChannels = scenario == "owned_raw_shape_other" ? 2 : 4
            settled.inputChannels = rawChannels
            settled.route.inputs[0] = .init(uid: "test-input", type: "MicrophoneBuiltIn", channels: rawChannels)
        case "identity", "empty_uid": settled.route.inputs[0] = .init(uid: scenario == "empty_uid" ? "" : "other-input", type: "MicrophoneBuiltIn", channels: 1)
        case "input_type": settled.route.inputs[0] = .init(uid: "test-input", type: "BluetoothHFP", channels: 1)
        case "cardinality": settled.route.inputs.append(.init(uid: "additional-input", type: "MicrophoneBuiltIn", channels: 1))
        case "output_route": settled.route.outputs[0] = .init(uid: "other-output", type: "Speaker", channels: 2)
        case "output_channels": settled.outputChannels += 1
        case "unavailable": settled.inputAvailable = false
        case "zero_input_channels": settled.inputChannels = 0
        case "unknown_input_shape": settled.route.inputs[0] = .init(uid: "test-input", type: "MicrophoneBuiltIn", channels: 0)
        case "configuration": settled.configuration.mode = AVAudioSession.Mode.default.rawValue
        case "rate": settled.sampleRate = 44100
        default: break
        }
        let media = DeviceOwner(token: 910, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
        media.ready = true
        var reads = 0
        var started = false
        media.sessionFactsForTest = {
            reads += 1
            var snapshot = reads == 1 ? facts : settled
            if reads > 1 && scenario == "final_change" { snapshot.inputChannels += 1 }
            if reads > 1 && scenario == "getter_retirement" { media.retire() }
            if reads > 1 && scenario == "late_final_read" {
                media.consumeNotification(AVAudioSession.routeChangeNotification,
                    route: RouteChangeFacts(reason: reason, previous: route, current: facts),
                    began: ProcessInfo.processInfo.systemUptime)
            }
            return snapshot
        }
        media.graphForTest = { configure in
            try configure {
                var event = RouteChangeFacts(reason: reason, previous: route, current: settled)
                switch scenario {
                case "previous": event.previous = nil
                case "current_final_shape_mismatch": event.current.inputChannels += 1
                case "foreign_reason": event.reason = AVAudioSession.RouteChangeReason.newDeviceAvailable.rawValue
                case "unknown_reason": event.reason = nil
                default: break
                }
                let name: Notification.Name
                switch scenario {
                case "engine": name = .AVAudioEngineConfigurationChange
                case "interruption": name = AVAudioSession.interruptionNotification
                case "background": name = UIApplication.didEnterBackgroundNotification
                case "reset": name = AVAudioSession.mediaServicesWereResetNotification
                default: name = AVAudioSession.routeChangeNotification
                }
                if scenario == "end" { end(Unmanaged.passUnretained(media).toOpaque()) }
                else if !["no_event", "late", "missing_event_shape"].contains(scenario) {
                    media.consumeNotification(name, route: scenario == "missing" ? nil : event, began: ProcessInfo.processInfo.systemUptime)
                    if scenario == "duplicate" { media.consumeNotification(name, route: event, began: ProcessInfo.processInfo.systemUptime) }
                }
            }
            // Processed input stays mono even when raw hardware exposes more
            // channels. No raw-shape value is substituted into the converter.
            let graph = VoiceGraph(syntheticRate: 24000, inputRate: facts.sampleRate)
            let processedChannels = graph.inputFormat.channelCount
            graph.startForTest = {
                precondition(media.voiceProcessingSetup == nil, "setup exception survived engine start")
                precondition(processedChannels == 1)
                started = true
                if scenario == "late" {
                    media.consumeNotification(AVAudioSession.routeChangeNotification,
                        route: RouteChangeFacts(reason: reason, previous: route, current: facts), began: ProcessInfo.processInfo.systemUptime)
                }
            }
            return graph
        }
        let admitted = media.controlled { try? media.admittedGraph(generation: media.generation) }
        let valid = validCases.contains(scenario)
        precondition((admitted != nil) == valid, "VPIO setup admission mismatch: \(scenario)")
        precondition(started == (valid || scenario == "late"), "revoked setup started IO: \(scenario)")
        precondition(media.voiceProcessingSetup == nil)
        precondition(!media.tapInstalled && media.samples.isEmpty && media.totalInput == 0)
        media.retire(); media.controlled {}
        media.graphForTest = nil
        media.sessionFactsForTest = nil
        admitted?.startForTest = nil
    }
    print("PASS: actual owner VPIO-enable orchestration, four valid stable/raw-shape families, \(invalid.count) invalid hardware/output/format/lifecycle families, closed-before-start; synthetic starter, no IO")
}

#if KIKI_RUST_FINALIZATION_TESTS
@_silgen_name("kiki_ios_test_finalize_output")
private func rustFinalizeOutputForTest(_ owner: UnsafeMutableRawPointer, _ scenario: UInt32) -> Int32
func runRustFinalizationRegression() {
    for scenario: UInt32 in [0, 1, 2, 3, 4, 5, 6, 8] {
        let media = DeviceOwner(token: 940 + UInt64(scenario), rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
        media.ready = true
        media.graphForTest = { _ in VoiceGraph(syntheticRate: 24000, inputRate: 48000) }
        precondition(media.beginOutput() == 0)
        let graph = media.graph!
        let range = media.appendRange(count: scenario == 5 ? 101 : 100, start: 0)!
        if scenario != 4 { media.complete(range, generation: media.generation, callbackType: .dataPlayedBack) }
        if scenario == 8 {
            _ = media.appendRange(count: 100, start: 100)!
            // Native qualification predates a delayed worker poll; queued suffix stalls.
            Thread.sleep(forTimeInterval: 2.1)
        }
        graph.rejectMute = scenario == 0 || scenario == 2
        // Rust Drop releases this retained handle after its real finalizer call.
        let result = rustFinalizeOutputForTest(Unmanaged.passRetained(media).toOpaque(), scenario)
        precondition(result == 1, "Rust/native finalization admitted failed cleanup or lost normal/interrupt result: \(scenario)")
        media.controlled {}
        precondition(media.graph == nil && !graph.running && !graph.playing)
        media.graphForTest = nil
    }
    let capture = DeviceOwner(token: 947, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
    capture.ready = true
    capture.graphForTest = { _ in VoiceGraph(syntheticRate: 24000, inputRate: 48000) }
    precondition(capture.beginCapture() == 0)
    // Converted-input fixture only; real conversion/EOF is covered separately.
    capture.samples = Array(repeating: 1, count: 967)
    capture.totalInput = 967
    precondition(rustFinalizeOutputForTest(Unmanaged.passRetained(capture).toOpaque(), 7) == 1,
                 "Rust/native capture lost exact framing/release or fresh-use recovery")
    capture.controlled {}
    precondition(capture.graph == nil && capture.samples.isEmpty && capture.converter == nil)
    capture.graphForTest = nil
    print("PASS: real Rust finish_output/native C ABI rejects mute-failed normal completion, accepts successful cleanup, preserves interrupted cursor and rejects missing final count, stalled output, invalid evidence and framing; delayed polls retain original completion time; exact capture release/repeated PTT/fresh operation; synthetic IO only")
}
#endif

private enum TestForegroundActivity {
    static var generation = 0
    static var active = false

    static func changed(_ active: Bool) {
        if self.active != active { generation += 1 }
        self.active = active
    }
}

func runPreparationAuthorityRegression() {
    rioObserveActivity { TestForegroundActivity.changed($0) }
    let notifications = NotificationCenter.default
    let transitions: [(Notification.Name, Notification.Name)] = [
        (UIApplication.didEnterBackgroundNotification, UIApplication.didBecomeActiveNotification),
        (UIApplication.willResignActiveNotification, UIApplication.didBecomeActiveNotification),
        (UIScene.willDeactivateNotification, UIScene.didActivateNotification),
    ]
    notifications.post(name: UIApplication.didBecomeActiveNotification, object: nil)
    for (offset, transition) in transitions.enumerated() {
        let (deactivate, activate) = transition
        assertRetiredPreparation(token: UInt64(929 + 2 * offset)) {
            notifications.post(name: deactivate, object: nil)
            notifications.post(name: activate, object: nil)
        }
    }
    print("PASS: queued stale media preparation cannot reach native audio setup after background or inactive-only re-entry")
}

private func assertRetiredPreparation(token: UInt64, cycleActivity: () -> Void) {
    let media = DeviceOwner(token: token, rate: 24000, frame: 480, inputCap: 480000,
                            outputCap: 48000, rangeCap: 256)
    let originatingForeground = TestForegroundActivity.generation
    var queued: (() -> Void)?
    var preparationCount = 0
    media.reachedPreparationForTest = { preparationCount += 1 }
    media.prepare(authorized: { TestForegroundActivity.generation == originatingForeground }, schedule: { queued = $0 })
    precondition(queued != nil && preparationCount == 0)
    cycleActivity()
    queued?()
    precondition(preparationCount == 0 && media.fault && !media.ready && media.observers.isEmpty)

    let successor = DeviceOwner(token: token + 1, rate: 24000, frame: 480, inputCap: 480000,
                                outputCap: 48000, rangeCap: 256)
    let currentForeground = TestForegroundActivity.generation
    successor.reachedPreparationForTest = { preparationCount += 1 }
    successor.prepare(authorized: { TestForegroundActivity.generation == currentForeground }, schedule: { queued = $0 })
    queued?()
    precondition(preparationCount == 1 && !successor.fault && !successor.ready)
}

func runActivationPreparationRegression() {
    let route = RouteIdentity(inputs: [.init(uid: "test-input", type: "MicrophoneBuiltIn", channels: 1)],
                              outputs: [.init(uid: "test-output", type: "Speaker", channels: 2)])
    let facts = SessionFacts(route: route, configuration: .desired, sampleRate: 48000,
                             inputChannels: 1, outputChannels: 2, inputAvailable: true)
    let reason = AVAudioSession.RouteChangeReason.categoryChange.rawValue
    let validSetup = ["delayed", "pending", "pending_pre_active"]
    let reactivationCases = ["reactivated_input", "reactivated_active_input", "reactivated_other_mic", "reactivated_output", "reactivated_output_channels", "reactivated_rate"]
    let invalid = ["previous", "identity", "configuration", "rate", "channels", "missing", "duplicate", "unknown", "engine", "interruption", "background", "reset", "end", "capture_attempt", "output_attempt", "pending_mismatch", "failed_unavailable"]
    for categoryChange in [false, true] {
        for scenario in validSetup + invalid + reactivationCases + reactivationCases.map({ "pending_\($0)" }) {
            let pendingReactivation = scenario.hasPrefix("pending_reactivated_")
            let routeCase = pendingReactivation ? String(scenario.dropFirst("pending_".count)) : scenario
            let validReactivation = !categoryChange && routeCase == "reactivated_input"
            var initial = facts
            if categoryChange {
                initial.configuration = SessionConfiguration(category: AVAudioSession.Category.ambient.rawValue,
                    mode: AVAudioSession.Mode.default.rawValue, options: 0)
                initial.route = RouteIdentity(inputs: [], outputs: [.init(uid: "test-output", type: "Speaker", channels: 1)])
                initial.inputChannels = 0; initial.outputChannels = 1; initial.inputAvailable = false
            } else if reactivationCases.contains(routeCase) {
                initial.route.inputs = []
                initial.inputChannels = 0
                initial.inputAvailable = false
            }
            var prepared = facts
            if reactivationCases.contains(routeCase) && routeCase != "reactivated_active_input" {
                prepared.inputChannels = 0
            }
            let media = DeviceOwner(token: 930, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
            precondition(media.armInitialPreparation(initial, generation: 1))
            precondition(media.initialSetupRoute != nil, "owned activation did not arm unchanged-category setup")
            precondition(!media.armInitialPreparation(initial, generation: 1), "preparation was armed twice")
            var event = RouteChangeFacts(reason: reason, previous: initial.route, current: facts)
            switch routeCase {
            case "previous": event.previous = nil
            case "identity": event.current.route.inputs[0] = .init(uid: "foreign", type: "MicrophoneBuiltIn", channels: 1)
            case "configuration": event.current.configuration.mode = AVAudioSession.Mode.default.rawValue
            case "rate": event.current.sampleRate = 44100
            case "channels": event.current.inputChannels += 1
            case "reactivated_active_input":
                event.current.inputChannels = 4
            case "reactivated_other_mic":
                event.current.inputChannels = 4
                event.current.route.inputs[0] = .init(uid: "foreign", type: "MicrophoneBuiltIn", channels: 1)
            case "reactivated_output":
                event.current.inputChannels = 4
                event.current.route.outputs[0] = .init(uid: "foreign", type: "Speaker", channels: 2)
            case "reactivated_output_channels":
                event.current.inputChannels = 4
                event.current.outputChannels = 1
            case "reactivated_rate":
                event.current.inputChannels = 4
                event.current.sampleRate = 44100
            case "unknown": event.reason = nil
            case "pending_mismatch": event.current.inputChannels += 1
            case "pending_pre_active": event.current = initial; event.current.configuration = .desired
            default: break
            }
            if pendingReactivation || ["pending", "pending_pre_active", "pending_mismatch", "duplicate"].contains(scenario) {
                media.consumeNotification(AVAudioSession.routeChangeNotification, route: event, began: ProcessInfo.processInfo.systemUptime)
                precondition(!media.ready, "callback published readiness before complete preparation")
            }
            if scenario == "failed_unavailable" {
                var unavailable = facts; unavailable.inputAvailable = false
                precondition(!media.commitPreparation(unavailable, generation: 1))
                precondition(!media.armInitialPreparation(initial, generation: 1), "failed first preparation was rearmed")
            } else if scenario == "duplicate" || scenario == "pending_mismatch" ||
                        (pendingReactivation && !validReactivation) {
                if scenario == "duplicate" { media.consumeNotification(AVAudioSession.routeChangeNotification, route: event, began: ProcessInfo.processInfo.systemUptime) }
                precondition(!media.commitPreparation(prepared, generation: 1))
            } else {
                precondition(media.commitPreparation(prepared, generation: 1))
                if scenario == "end" {
                    end(Unmanaged.passUnretained(media).toOpaque())
                    precondition(!media.commitPreparation(facts, generation: 1), "stale preparation revived End authority")
                }
                if scenario == "capture_attempt" || scenario == "output_attempt" {
                    media.graphForTest = { _ in throw NSError(domain: "TestStopsBeforeIO", code: 1) }
                    precondition((scenario == "capture_attempt" ? media.beginCapture() : media.beginOutput()) == -1)
                    media.graphForTest = nil
                }
                if !pendingReactivation && scenario != "pending" && scenario != "pending_pre_active" {
                    let name: Notification.Name
                    switch scenario {
                    case "engine": name = .AVAudioEngineConfigurationChange
                    case "interruption": name = AVAudioSession.interruptionNotification
                    case "background": name = UIApplication.didEnterBackgroundNotification
                    case "reset": name = AVAudioSession.mediaServicesWereResetNotification
                    default: name = AVAudioSession.routeChangeNotification
                    }
                    media.consumeNotification(name, route: scenario == "missing" ? nil : event,
                                              began: ProcessInfo.processInfo.systemUptime)
                }
            }
            let valid = validSetup.contains(scenario) || validReactivation
            precondition((media.ready && !media.fault) == valid, "activation setup mismatch: \(categoryChange)/\(scenario)")
            precondition(media.initialSetupRoute == nil)
            precondition(!media.armInitialPreparation(initial, generation: media.generation), "retired/consumed setup rearmed")
            if valid {
                media.consumeNotification(AVAudioSession.routeChangeNotification, route: event, began: ProcessInfo.processInfo.systemUptime)
                precondition(media.fault && !media.ready, "duplicate post-prepare event survived")
            }
            media.controlled {}
            precondition(media.graph == nil && !media.tapInstalled && media.samples.isEmpty)
        }
    }
    let fresh = DeviceOwner(token: 931, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
    precondition(fresh.armInitialPreparation(facts, generation: 1) && fresh.commitPreparation(facts, generation: 1))
    precondition(fresh.ready && fresh.graph == nil && !fresh.tapInstalled)
    print("PASS: actual preparation arming for category+activation-only setup, pending/delayed commit, exact facts/one-event budget, media/End/lifecycle/stale closure; no session/engine IO")
}

func runWarmOutputGraphRegression() {
    let media = DeviceOwner(token: 921, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
    media.ready = true
    media.graphForTest = { _ in VoiceGraph(syntheticRate: 24000, inputRate: 48000) }
    precondition(media.beginOutput() == 0)
    let graph = media.graph!
    _ = media.stopOutput()
    precondition(media.graph === graph && graph.running && graph.syntheticMuted,
                 "normal output stop discarded the operation's warmed VPIO graph")
    end(Unmanaged.passUnretained(media).toOpaque())
    media.graphForTest = nil
    let failure = DeviceOwner(token: 924, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
    failure.ready = true
    failure.graphForTest = { _ in VoiceGraph(syntheticRate: 24000, inputRate: 48000) }
    precondition(failure.beginOutput() == 0)
    let invalid = failure.graph!
    invalid.rejectMute = true
    precondition(failure.stopOutput() == -1)
    failure.controlled {}
    precondition(failure.fault && !failure.ready && failure.graph == nil && !invalid.running,
                 "output-stop mute failure retained native authority")
    failure.graphForTest = nil
    print("PASS: output stop retains warm muted graph, native-mute failure revokes/stops; synthetic IO only")
}

func runWarmOperationGraphRegression() {
    func make(_ token: UInt64) -> DeviceOwner {
        let media = DeviceOwner(token: token, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
        media.ready = true
        media.graphForTest = { _ in VoiceGraph(syntheticRate: 24000, inputRate: 48000) }
        return media
    }
    let media = make(920)
    precondition(media.graph == nil && !media.tapInstalled)
    precondition(media.beginCapture() == 0)
    let graph = media.graph!
    let epoch = media.captureEpoch
    let conversion = media.converter!
    let buffer = AVAudioPCMBuffer(pcmFormat: graph.inputFormat, frameCapacity: 480)!
    buffer.frameLength = 480
    buffer.floatChannelData![0].initialize(repeating: 0.2, count: 480)
    precondition(media.receiveCapture(buffer, time: AVAudioTime(sampleTime: 0, atRate: 48000), conversion: conversion, epoch: epoch))
    precondition(media.stopCapture() == 0)
    precondition(media.graph === graph && graph.running && graph.syntheticMuted,
                 "PTT release discarded the operation's warmed muted VPIO graph")
    precondition(!graph.syntheticTapPresent && !media.capturing && media.converter == nil)
    let committed = media.totalInput
    precondition(committed > 0)
    precondition(!media.receiveCapture(buffer, time: AVAudioTime(sampleTime: 480, atRate: 48000), conversion: conversion, epoch: epoch))
    precondition(media.totalInput == committed)
    precondition(media.beginCapture() == 0 && media.graph === graph)
    precondition(media.totalInput == 0 && media.samples.isEmpty, "successor replayed committed input")
    precondition(!media.receiveCapture(buffer, time: AVAudioTime(sampleTime: 480, atRate: 48000), conversion: conversion, epoch: epoch))
    precondition(media.stopCapture() == 0)
    precondition(media.beginOutput() == 0 && media.graph === graph && graph.syntheticMuted && !graph.syntheticTapPresent)
    let oldGeneration = media.generation
    let range = media.appendRange(count: 100, start: 0)!
    media.complete(range, generation: oldGeneration, callbackType: .dataConsumed)
    precondition(media.evidenced == 0)
    media.complete(range, generation: oldGeneration, callbackType: .dataPlayedBack)
    precondition(media.stopOutput() == 0)
    precondition(media.graph === graph && graph.running && !graph.playing && graph.syntheticMuted)
    precondition(media.beginOutput() == 0 && media.graph === graph)
    media.complete(range, generation: oldGeneration, callbackType: .dataPlayedBack)
    precondition(media.evidenced == 0, "old output completion reached successor")
    precondition(media.beginCapture() == 0)
    _ = media.stopOutput()
    precondition(media.capturing && graph.running && !graph.syntheticMuted && graph.syntheticTapPresent)
    precondition(media.stopCapture() == 0 && graph.syntheticMuted && graph.running)
    end(Unmanaged.passUnretained(media).toOpaque())
    precondition(media.graph == nil && !graph.running && !graph.playing && graph.syntheticMuted && !graph.syntheticTapPresent)
    precondition(media.samples.isEmpty && media.ranges.isEmpty && media.converter == nil)
    media.complete(range, generation: oldGeneration, callbackType: .dataPlayedBack)
    precondition(media.evidenced == 0)
    // A genuine post-teardown event still retires authority, without an End exception.
    media.consumeNotification(AVAudioSession.routeChangeNotification, route: nil,
        began: ProcessInfo.processInfo.systemUptime, routeReason: AVAudioSession.RouteChangeReason.routeConfigurationChange.rawValue)
    precondition(media.fault && !media.ready && media.beginCapture() == -1)
    media.controlled {}
    for name in [AVAudioSession.routeChangeNotification, .AVAudioEngineConfigurationChange,
                 AVAudioSession.interruptionNotification, UIApplication.didEnterBackgroundNotification,
                 AVAudioSession.mediaServicesWereResetNotification] {
        let faulted = make(922)
        precondition(faulted.beginCapture() == 0 && faulted.stopCapture() == 0)
        let warm = faulted.graph!
        faulted.consumeNotification(name, route: nil, began: ProcessInfo.processInfo.systemUptime)
        faulted.controlled {}
        precondition(faulted.fault && !faulted.ready && faulted.graph == nil && !warm.running && warm.syntheticMuted)
    }
    let stopped = make(923)
    precondition(stopped.beginCapture() == 0 && stopped.stopCapture() == 0)
    stopped.graph!.syntheticRunning = false // Hardware stopped before notification delivery.
    precondition(stopped.beginCapture() == -1 && stopped.fault)
    stopped.controlled {}
    print("PASS: operation-warm graph across repeated PTT/output, native-mute/no-tap gap, exact EOF/epoch/cursor fences, independent cancellation, actual End/fault cleanup; synthetic IO only")
}

func runSharedGraphRegression() {
    func make() -> DeviceOwner {
        let media = DeviceOwner(token: 901, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
        media.ready = true
        media.graphForTest = { _ in VoiceGraph(syntheticRate: 24000) }
        return media
    }
    let media = make()
    precondition(media.graph == nil && media.inputEngine == nil && media.outputEngine == nil && !media.tapInstalled)
    precondition(media.beginOutput() == 0)
    let shared = media.graph!
    precondition(shared.syntheticMuted && media.inputMuted && !media.capturing && !media.tapInstalled)
    precondition(media.samples.isEmpty && media.totalInput == 0 && media.inputEngine == nil)
    precondition(media.beginCapture() == 0)
    precondition(media.graph === shared && media.inputEngine === media.outputEngine,
                 "input and output did not share the same graph")
    precondition(!shared.syntheticMuted && !media.inputMuted && media.tapInstalled)
    let format = shared.inputFormat
    let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 1001)!
    buffer.frameLength = 1001
    buffer.floatChannelData![0].initialize(repeating: 0.2, count: 1001)
    let epoch = media.captureEpoch
    let conversion = media.converter!
    precondition(media.receiveCapture(buffer, time: AVAudioTime(sampleTime: 0, atRate: format.sampleRate), conversion: conversion, epoch: epoch))
    precondition(media.totalInput > 0)
    let oldRange = media.appendRange(count: 100, start: 0)!
    let outputGeneration = media.generation
    precondition(media.stopOutput() == 0)
    precondition(media.graph === shared && shared.running && media.capturing && !shared.syntheticMuted,
                 "output cancellation stopped admitted input")
    precondition(media.receiveCapture(buffer, time: AVAudioTime(sampleTime: 1001, atRate: format.sampleRate), conversion: conversion, epoch: epoch))
    precondition(media.beginOutput() == 0 && media.graph === shared && !shared.syntheticMuted)
    media.complete(oldRange, generation: outputGeneration, callbackType: .dataPlayedBack)
    precondition(media.evidenced == 0 && !oldRange.completed, "cancelled completion reached successor")
    let range = media.appendRange(count: 100, start: 0)!
    let liveGeneration = media.generation
    precondition(media.stopCapture() == 0)
    precondition(media.graph === shared && shared.running && shared.playing,
                 "capture release stopped pending output")
    precondition(shared.syntheticMuted && media.inputMuted && !shared.syntheticTapPresent && !media.tapInstalled)
    let releasedTotal = media.totalInput
    precondition(!media.receiveCapture(buffer, time: AVAudioTime(sampleTime: 2002, atRate: format.sampleRate), conversion: conversion, epoch: epoch))
    precondition(media.totalInput == releasedTotal)
    media.complete(range, generation: liveGeneration, callbackType: .dataPlayedBack)
    precondition(media.evidenced == 100 && media.ranges.allSatisfy { $0.completed })
    precondition(media.stopOutput() == 0)
    precondition(media.graph === shared && shared.running && shared.syntheticMuted,
                 "operation lost warmed muted graph after output completion")
    precondition(media.beginCapture() == 0 && media.graph === shared)
    let successor = media.graph!
    end(Unmanaged.passUnretained(media).toOpaque())
    precondition(media.inputMuted && successor.syntheticMuted && !successor.syntheticTapPresent && !successor.running)
    precondition(media.graph == nil && !media.capturing && !media.tapInstalled)

    let releaseFailure = make()
    precondition(releaseFailure.beginCapture() == 0 && releaseFailure.beginOutput() == 0)
    let failing = releaseFailure.graph!
    failing.rejectMute = true
    precondition(releaseFailure.stopCapture() == -1, "failed native release mute committed input")
    releaseFailure.controlled {}
    precondition(releaseFailure.fault && !releaseFailure.ready && releaseFailure.inputMuted)
    precondition(!failing.running && !failing.syntheticTapPresent && releaseFailure.graph == nil)

    for demand in ["capture", "output"] {
        let unavailable = make()
        let invalid = VoiceGraph(syntheticRate: 24000)
        invalid.rejectMute = true
        unavailable.graphForTest = { _ in invalid }
        let result = demand == "capture" ? unavailable.beginCapture() : unavailable.beginOutput()
        precondition(result == -1, "unverified mute admitted \(demand)")
        unavailable.controlled {}
        precondition(unavailable.fault && !unavailable.ready && unavailable.player == nil && !unavailable.tapInstalled)
        precondition(!invalid.running && unavailable.samples.isEmpty && unavailable.totalInput == 0)
    }
    for notification in [AVAudioSession.routeChangeNotification, AVAudioSession.interruptionNotification,
                         .AVAudioEngineConfigurationChange, UIApplication.didEnterBackgroundNotification] {
        let retiring = make()
        precondition(retiring.beginCapture() == 0 && retiring.beginOutput() == 0)
        let graph = retiring.graph!
        retiring.consumeNotification(notification, route: nil, began: ProcessInfo.processInfo.systemUptime)
        retiring.controlled {}
        precondition(retiring.fault && !retiring.ready && retiring.inputMuted && !retiring.capturing)
        precondition(graph.syntheticMuted && !graph.syntheticTapPresent && !graph.running)
        precondition(retiring.graph == nil && retiring.player == nil && retiring.samples.isEmpty)
    }
    print("PASS: synthetic-IO shared graph, output-only mute/no tap, acknowledged ingress, independent cancellation/release, End, stale completions and unavailable-native-mute fail closed (NOT native DSP proof)")
}

func runIngressGateRegression() {
    let media = DeviceOwner(token: 900, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
    media.ready = true
    let format = AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 1)!
    let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 480)!
    buffer.frameLength = 480
    buffer.floatChannelData![0].initialize(repeating: 0.2, count: 480)
    let conversion = AVAudioConverter(from: format, to: media.wireFormat)!
    let epoch = media.captureEpoch
    precondition(!media.receiveCapture(buffer, time: AVAudioTime(sampleTime: 0, atRate: 48000), conversion: conversion, epoch: epoch))
    precondition(media.samples.isEmpty && media.totalInput == 0, "pre-admission ingress retained PCM")
    media.capturing = true
    precondition(!media.receiveCapture(buffer, time: AVAudioTime(sampleTime: 0, atRate: 48000), conversion: conversion, epoch: epoch), "muted ingress was admitted")
    precondition(media.samples.isEmpty && media.totalInput == 0, "muted ingress retained PCM")
    media.inputMuted = false
    precondition(media.receiveCapture(buffer, time: AVAudioTime(sampleTime: 0, atRate: 48000), conversion: conversion, epoch: epoch))
    precondition(media.totalInput > 0, "fresh acknowledged input was excluded")
    let admitted = media.totalInput
    media.inputMuted = true
    precondition(!media.receiveCapture(buffer, time: AVAudioTime(sampleTime: 480, atRate: 48000), conversion: conversion, epoch: epoch))
    precondition(media.totalInput == admitted)
    print("PASS: pre-admission/muted ingress excluded; fresh unmuted acknowledged ingress admitted")
}

func runNativeVoiceProcessingAdmission() {
    precondition(AVAudioApplication.shared.recordPermission == .granted)
    precondition(Bundle.main.object(forInfoDictionaryKey: "NSMicrophoneUsageDescription") != nil)
    let session = AVAudioSession.sharedInstance()
    try! session.setCategory(.playAndRecord, mode: .voiceChat, options: [.defaultToSpeaker, .allowBluetoothHFP])
    try! session.setActive(true)
    let media = DeviceOwner(token: 902, rate: 24000, frame: 480, inputCap: 480000, outputCap: 48000, rangeCap: 256)
    media.ready = true
    let notificationLock = NSLock()
    var notifications: [AVAudioEngine] = []
    var notificationCount = 0
    var configured: VoiceGraph?
    media.graphForTest = { _ in
        let actual = try VoiceGraph(rate: 24000) // Actual graph, not synthetic IO.
        configured = actual
        return actual
    }
    let observer = NotificationCenter.default.addObserver(forName: .AVAudioEngineConfigurationChange,
        object: nil, queue: nil) { notification in
        notificationLock.lock()
        notificationCount += 1
        if notifications.count < 8, let engine = notification.object as? AVAudioEngine { notifications.append(engine) }
        notificationLock.unlock()
        // Same fail-closed consumer as the application's global engine observer.
        media.consumeNotification(.AVAudioEngineConfigurationChange, route: nil, began: ProcessInfo.processInfo.systemUptime)
    }
    defer { NotificationCenter.default.removeObserver(observer) }
    let result = media.beginOutput() // Actual production graph, NO IO double.
    notificationLock.lock()
    let total = notificationCount
    let owned = notifications.filter { $0 === configured?.engine }.count
    notificationLock.unlock()
    print("NATIVE_VP_ADMISSION configuration_notifications=\(total) owned_configuration_notifications=\(owned) identity_capacity=8")
    if result == 0 {
        precondition(media.graph!.engine.inputNode.isVoiceProcessingInputMuted)
        precondition(!media.tapInstalled && media.samples.isEmpty && media.totalInput == 0)
        _ = media.stopOutput()
        print("NATIVE_VP_ADMISSION supported=true mute_verified=true no_input_tap=true")
    } else {
        media.controlled {}
        precondition(media.fault && !media.ready && media.graph == nil && media.player == nil)
        precondition(!media.tapInstalled && media.samples.isEmpty && media.totalInput == 0)
        print("NATIVE_VP_ADMISSION supported=false fail_closed=true no_tap_play_or_pcm=true")
    }
}

func runVoiceProcessingCapability(activeInput: Bool = false) {
    print("VP_CAPABILITY permission=\(AVAudioApplication.shared.recordPermission.rawValue) usage_declared=\(Bundle.main.object(forInfoDictionaryKey: "NSMicrophoneUsageDescription") != nil)")
    fflush(stdout)
    guard AVAudioApplication.shared.recordPermission == .granted,
          Bundle.main.object(forInfoDictionaryKey: "NSMicrophoneUsageDescription") != nil else {
        fatalError("Probe permission/usage preconditions unmet; no DSP verdict")
    }
    let session = AVAudioSession.sharedInstance()
    do {
        try session.setCategory(.playAndRecord, mode: .voiceChat, options: [.defaultToSpeaker, .allowBluetoothHFP])
        try session.setActive(true)
    } catch {
        let error = error as NSError
        fputs("VP_CAPABILITY session_error domain=\(error.domain) code=\(error.code)\n", stderr)
        fatalError("VP session preparation failed")
    }
    let engine = AVAudioEngine()
    let input = engine.inputNode
    let output = engine.outputNode
    var probeTapInstalled = false
    do {
        try input.setVoiceProcessingEnabled(true)
        engine.connect(engine.mainMixerNode, to: output, format: input.outputFormat(forBus: 0))
        let callbackLock = NSLock()
        var callbacks = 0
        var frames: UInt64 = 0
        if activeInput {
            // Explicit test-admitted window: count metadata only, never read PCM.
            input.installTap(onBus: 0, bufferSize: 480, format: input.outputFormat(forBus: 0)) { buffer, _ in
                callbackLock.lock()
                callbacks += 1
                frames += UInt64(buffer.frameLength)
                callbackLock.unlock()
            }
            probeTapInstalled = true
        }
        engine.prepare()
        input.isVoiceProcessingInputMuted = true
        print("VP_CAPABILITY prepared=true input=\(input.isVoiceProcessingEnabled) output=\(output.isVoiceProcessingEnabled) muted=\(input.isVoiceProcessingInputMuted) input_format=\(input.outputFormat(forBus: 0).sampleRate)/\(input.outputFormat(forBus: 0).channelCount) output_format=\(output.inputFormat(forBus: 0).sampleRate)/\(output.inputFormat(forBus: 0).channelCount)")
        fflush(stdout)
        guard input.isVoiceProcessingEnabled && output.isVoiceProcessingEnabled else { engine.stop(); fatalError("VP activation unavailable; no fallback") }
        // The optional explicitly admitted test tap counts metadata only.
        // No PCM retention or muted-speech listener; output is synthetic silence.
        try engine.start()
        input.isVoiceProcessingInputMuted = true
        input.isVoiceProcessingAGCEnabled = true
        Thread.sleep(forTimeInterval: 0.2)
        if let unit = input.audioUnit {
            let component = AudioComponentInstanceGetComponent(unit)
            var description = AudioComponentDescription()
            let componentStatus = AudioComponentGetDescription(component, &description)
            print("VP_CAPABILITY component_status=\(componentStatus) subtype=\(description.componentSubType) is_voice_io=\(description.componentSubType == kAudioUnitSubType_VoiceProcessingIO)")
            for (name, id, scope, element) in [
                ("input_io", kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Input, UInt32(1)),
                ("output_io", kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Output, UInt32(0)),
                ("mute0", kAUVoiceIOProperty_MuteOutput, kAudioUnitScope_Global, UInt32(0)),
                ("mute1", kAUVoiceIOProperty_MuteOutput, kAudioUnitScope_Global, UInt32(1)),
                ("agc0", kAUVoiceIOProperty_VoiceProcessingEnableAGC, kAudioUnitScope_Global, UInt32(0)),
                ("agc1", kAUVoiceIOProperty_VoiceProcessingEnableAGC, kAudioUnitScope_Global, UInt32(1))
            ] {
                var value: UInt32 = 999
                var size = UInt32(MemoryLayout<UInt32>.size)
                let status = AudioUnitGetProperty(unit, id, scope, element, &value, &size)
                print("VP_CAPABILITY property=\(name) status=\(status) value=\(value) size=\(size)")
            }
            for element: UInt32 in [0, 1] {
                var desired: UInt32 = 1
                let setStatus = AudioUnitSetProperty(unit, kAUVoiceIOProperty_MuteOutput, kAudioUnitScope_Global, element, &desired, UInt32(MemoryLayout<UInt32>.size))
                var value: UInt32 = 999
                var size = UInt32(MemoryLayout<UInt32>.size)
                let getStatus = AudioUnitGetProperty(unit, kAUVoiceIOProperty_MuteOutput, kAudioUnitScope_Global, element, &value, &size)
                print("VP_CAPABILITY direct_mute_element=\(element) set_status=\(setStatus) get_status=\(getStatus) value=\(value)")
            }
        } else { print("VP_CAPABILITY underlying_audio_unit=absent") }
        callbackLock.lock()
        let observedCallbacks = callbacks
        let observedFrames = frames
        callbackLock.unlock()
        print("VP_CAPABILITY active_input_test=\(activeInput) callbacks=\(observedCallbacks) frames=\(observedFrames)")
        print("VP_CAPABILITY running=\(engine.isRunning) input=\(input.isVoiceProcessingEnabled) output=\(output.isVoiceProcessingEnabled) agc=\(input.isVoiceProcessingAGCEnabled) muted=\(input.isVoiceProcessingInputMuted)")
        fflush(stdout)
        let verifiedMute = input.isVoiceProcessingInputMuted
        if probeTapInstalled { input.removeTap(onBus: 0); probeTapInstalled = false }
        engine.stop()
        guard verifiedMute else { fatalError("Native VP mute readback not established in this graph; no fallback") }
        print("VP_CAPABILITY stopped=\(!engine.isRunning)")
        fflush(stdout)
    } catch {
        if probeTapInstalled { input.removeTap(onBus: 0) }
        engine.stop()
        let error = error as NSError
        print("VP_CAPABILITY unsupported domain=\(error.domain) code=\(error.code)")
        fflush(stdout)
        fatalError("Voice Processing capability failed; no fallback")
    }
}

func runCaptureRegression(_ scenario: String) {
    let media = DeviceOwner(token: 2, rate: 24000, frame: 480, inputCap: 480000,
                            outputCap: 48000, rangeCap: 256)
    media.ready = true
    media.capturing = true
    media.inputMuted = false
    let format = AVAudioFormat(standardFormatWithSampleRate: 44100, channels: 1)!
    let conversion = AVAudioConverter(from: format, to: media.wireFormat)!
    media.converter = conversion
    var input = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 1001)!
    input.frameLength = 1001
    input.floatChannelData![0].initialize(repeating: 0.2, count: 1001)
    let epoch = media.captureEpoch
    media.receiveCapture(input, time: AVAudioTime(sampleTime: 0, atRate: 44100),
                         conversion: conversion, epoch: epoch)
    precondition(media.ready && !media.samples.isEmpty)
    if scenario == "late" {
        let playbackGeneration = media.generation
        runningTestOutput(media)
        let completedPlayback = media.appendRange(count: 10, start: 0)!
        precondition(media.stopCapture() == 0)
        media.complete(completedPlayback, generation: playbackGeneration, callbackType: .dataPlayedBack)
        precondition(media.evidenced == 10, "capture release invalidated accounted playback")
        media.samples.removeAll()
        media.totalInput = 0
        let successor = AVAudioConverter(from: format, to: media.wireFormat)!
        media.converter = successor
        media.capturing = true
        media.inputMuted = false
        let accepted = media.receiveCapture(input, time: AVAudioTime(sampleTime: 1001, atRate: 44100),
                                            conversion: conversion, epoch: epoch)
        precondition(!accepted && media.ready && media.totalInput == 0 && media.samples.isEmpty,
                     "retired capture callback was accepted by successor")
        precondition(media.generation == playbackGeneration,
                     "capture release invalidated unrelated playback")
        precondition(media.receiveCapture(input, time: AVAudioTime(sampleTime: 0, atRate: 44100),
                                         conversion: successor, epoch: media.captureEpoch))
        precondition(media.totalInput > 0, "fresh capture could not admit new speech")
    } else {
        let next: AVAudioTime
        switch scenario {
        case "gap": next = AVAudioTime(sampleTime: 1002, atRate: 44100)
        case "overlap": next = AVAudioTime(sampleTime: 1000, atRate: 44100)
        case "timestamp": next = AVAudioTime(hostTime: 1)
        case "rate": next = AVAudioTime(sampleTime: 1001, atRate: 48000)
        case "frames": input.frameLength = 0; next = AVAudioTime(sampleTime: 1001, atRate: 44100)
        case "format":
            input = AVAudioPCMBuffer(pcmFormat: AVAudioFormat(standardFormatWithSampleRate: 44100, channels: 2)!, frameCapacity: 1001)!
            input.frameLength = 1001
            next = AVAudioTime(sampleTime: 1001, atRate: 44100)
        case "capacity":
            input = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 8193)!
            input.frameLength = 8193
            next = AVAudioTime(sampleTime: 1001, atRate: 44100)
        default: next = AVAudioTime(sampleTime: 1001, atRate: 44100)
        }
        let previous = media.totalInput
        media.receiveCapture(input, time: next, conversion: conversion, epoch: epoch)
        if scenario == "positive" {
            precondition(media.ready && media.totalInput > previous)
            precondition(media.stopCapture() == 0)
            precondition(media.totalInput == UInt64(media.samples.count))
        } else {
            precondition(!media.ready && media.fault && media.totalInput == previous,
                         "unusable capture continuity evidence was appended")
            precondition(media.stopCapture() == -1, "partial capture was committed")
        }
    }
    print("PASS: capture regression \(scenario)")
}

#endif
