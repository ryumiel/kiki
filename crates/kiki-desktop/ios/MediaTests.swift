import Foundation
@_cdecl("kiki_ios_audio_status")
func audioStatusForTest(_ bytes: UnsafePointer<UInt8>, _ length: UInt32) { captureAudioStatusForTest(bytes, length) }
#if !KIKI_RUST_FINALIZATION_TESTS
@_cdecl("kiki_ios_media_retired")
func retiredSignalForTest(_ token: UInt64) {}
@_cdecl("kiki_ios_preparation_is_current")
func preparationAuthorityForTest(_ token: UInt64) -> Bool { false }
#endif
@main
struct MediaTests {
    static func main() {
        #if KIKI_RUST_FINALIZATION_TESTS
        if CommandLine.arguments.dropFirst().first == "rust-finalization" { runRustFinalizationRegression(); return }
        #else
        if CommandLine.arguments.dropFirst().first == "rust-finalization" { fatalError("rust-finalization requires the documented Rust-linked test build") }
        #endif
        if CommandLine.arguments.dropFirst().first == "preparation-authority" { runPreparationAuthorityRegression() }
        else if CommandLine.arguments.dropFirst().first == "activation-preparation" { runActivationPreparationRegression() }
        else if CommandLine.arguments.dropFirst().first == "warm-output-graph" { runWarmOutputGraphRegression() }
        else if CommandLine.arguments.dropFirst().first == "warm-operation-graph" { runWarmOperationGraphRegression() }
        else if CommandLine.arguments.dropFirst().first == "vp-revoked-start" { runRevokedGraphStartRegression() }
        else if CommandLine.arguments.dropFirst().first == "vp-end-during-setup" { runEndDuringGraphSetupRegression() }
        else if CommandLine.arguments.dropFirst().first == "vp-setup-notifications" { runVoiceSetupNotificationRegression() }
        else if CommandLine.arguments.dropFirst().first == "audio-status-retirement-gap" { runAudioStatusRetirementTests(beforeObservation: true) }
        else if CommandLine.arguments.dropFirst().first == "audio-status-retirement" { runAudioStatusRetirementTests() }
        else if CommandLine.arguments.dropFirst().first == "audio-status-commit" { runAudioStatusCommitTests() }
        else if CommandLine.arguments.dropFirst().first == "audio-status-commit-encoded" { runAudioStatusCommitTests(afterEncoding: true) }
        else if CommandLine.arguments.dropFirst().first == "audio-status-observer" { runAudioStatusObserverTests() }
        else if CommandLine.arguments.dropFirst().first == "audio-status" { runAudioStatusTests() }
        else if CommandLine.arguments.dropFirst().first == "native-vp-admission" { runNativeVoiceProcessingAdmission() }
        else if CommandLine.arguments.dropFirst().first == "shared-graph" { runSharedGraphRegression() }
        else if CommandLine.arguments.dropFirst().first == "ingress-gates" { runIngressGateRegression() }
        else if CommandLine.arguments.dropFirst().first == "voice-processing" { runVoiceProcessingCapability() }
        else if CommandLine.arguments.dropFirst().first == "voice-processing-active" { runVoiceProcessingCapability(activeInput: true) }
        else if CommandLine.arguments.count > 1 { runCaptureRegression(CommandLine.arguments[1]) }
        else { runMediaTests() }
    }
}
