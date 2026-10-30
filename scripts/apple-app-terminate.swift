import AppKit
import Foundation

// Test driver for the one application PID launched by apple-native-smoke.mjs.
// Normal AppKit termination exercises Tauri's ExitRequested/Exit cleanup path.
guard CommandLine.arguments.count == 3,
      let pid = Int32(CommandLine.arguments[1]), pid > 1,
      let application = NSRunningApplication(processIdentifier: pid),
      let actual = application.executableURL else {
    fatalError("Expected owned running app PID and exact executable path")
}
let expected = URL(fileURLWithPath: CommandLine.arguments[2]).resolvingSymlinksInPath()
let deadline = Date().addingTimeInterval(5)
while !application.isFinishedLaunching && !application.isTerminated && Date() < deadline {
    RunLoop.current.run(until: Date().addingTimeInterval(0.05))
}
guard actual.resolvingSymlinksInPath() == expected,
      application.isFinishedLaunching,
      !application.isTerminated else {
    fatalError("Owned app identity or launch state mismatch")
}
guard application.terminate() else {
    fatalError("Owned app refused normal termination")
}
