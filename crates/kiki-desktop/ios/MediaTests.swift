import Foundation
@_cdecl("kiki_ios_media_retired")
func retiredSignalForTest(_ token: UInt64) {}
@main
struct MediaTests {
    static func main() {
        if CommandLine.arguments.count > 1 { runCaptureRegression(CommandLine.arguments[1]) }
        else { runMediaTests() }
    }
}
