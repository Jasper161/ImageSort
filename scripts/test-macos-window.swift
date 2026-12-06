import CoreGraphics
import Foundation
import Metal

guard let gpu = MTLCreateSystemDefaultDevice() else {
    print("::notice::This runner has no Metal device. The window smoke test requires a Metal-capable Mac.")
    exit(0)
}

let app = Process()
app.executableURL = URL(fileURLWithPath: CommandLine.arguments[1])
try app.run()
defer {
    if app.isRunning {
        app.terminate()
        app.waitUntilExit()
    }
}

let deadline = Date().addingTimeInterval(30)
var visible = false
while app.isRunning && Date() < deadline {
    let windows = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID) as? [[String: Any]] ?? []
    visible = windows.contains {
        ($0[kCGWindowOwnerPID as String] as? Int32) == app.processIdentifier
            && ($0[kCGWindowLayer as String] as? Int) == 0
    }
    if visible { break }
    Thread.sleep(forTimeInterval: 0.25)
}
guard visible else {
    throw NSError(domain: "ImageSortWindowTest", code: 1,
                  userInfo: [NSLocalizedDescriptionKey: "ImageSort did not open a window within 30 seconds."])
}
print("ImageSort opened a window on \(gpu.name).")
