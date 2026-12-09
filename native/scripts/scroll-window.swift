// Scroll the first on-screen window of a pid at its centre, as a trackpad
// does: a gesture (began, changed..., ended) of `steps` events of `dy`
// pixels each, then momentum events. Negative dy scrolls down the page.
// Usage: scroll-window <pid> <dy> <steps>
import CoreGraphics
import Foundation

let args = CommandLine.arguments
guard args.count == 4, let pid = Int32(args[1]), let dy = Int32(args[2]), let steps = Int(args[3]) else {
    FileHandle.standardError.write("usage: scroll-window <pid> <dy> <steps>\n".data(using: .utf8)!)
    exit(2)
}
let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
var centre: CGPoint?
for window in windows {
    let owner = window[kCGWindowOwnerPID as String] as? Int32
    let layer = window[kCGWindowLayer as String] as? Int
    if owner == pid, layer == 0, let b = window[kCGWindowBounds as String] as? [String: CGFloat] {
        centre = CGPoint(x: (b["X"] ?? 0) + (b["Width"] ?? 0) / 2, y: (b["Y"] ?? 0) + (b["Height"] ?? 0) / 2)
        break
    }
}
guard let at = centre else { FileHandle.standardError.write("no window\n".data(using: .utf8)!); exit(1) }
CGWarpMouseCursorPosition(at)
if let move = CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: at, mouseButton: .left) {
    move.post(tap: .cghidEventTap)
}
usleep(100_000)

func post(_ dy: Int32, phase: Int64, momentum: Int64) {
    guard let e = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 1, wheel1: dy, wheel2: 0, wheel3: 0) else { return }
    e.location = at
    e.setIntegerValueField(.scrollWheelEventIsContinuous, value: 1)
    e.setIntegerValueField(.scrollWheelEventScrollPhase, value: phase)
    e.setIntegerValueField(.scrollWheelEventMomentumPhase, value: momentum)
    e.post(tap: .cghidEventTap)
    usleep(16_000)
}
// kCGScrollPhaseBegan 1, Changed 2, Ended 4; momentum Begin 1, Continue 2, End 3.
post(0, phase: 1, momentum: 0)
for _ in 0..<steps { post(dy, phase: 2, momentum: 0) }
post(0, phase: 4, momentum: 0)
post(dy, phase: 0, momentum: 1)
for i in 0..<steps { post(dy * Int32(steps - i) / Int32(steps), phase: 0, momentum: 2) }
post(0, phase: 0, momentum: 3)
print("scrolled \(steps) x \(dy) at \(at)")
