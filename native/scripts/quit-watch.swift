// Launch the console and time its quit from outside: print the unix time
// in ms when its last on-screen window left the screen (`window_gone`) and
// when the process ended (`exit`), one per line.
// Usage: quit-watch <binary> [arguments…]
import CoreGraphics
import Foundation

func now() -> Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

func onScreen(_ pid: pid_t) -> Bool {
    let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
    return windows.contains { window in
        (window[kCGWindowOwnerPID as String] as? Int32) == pid
            && (window[kCGWindowLayer as String] as? Int) == 0
    }
}

let arguments = Array(CommandLine.arguments.dropFirst())
guard let binary = arguments.first else {
    FileHandle.standardError.write("usage: quit-watch <binary> [arguments…]\n".data(using: .utf8)!)
    exit(2)
}
var argv: [UnsafeMutablePointer<CChar>?] = arguments.map { strdup($0) } + [nil]
var pid: pid_t = 0
let spawned = posix_spawn(&pid, binary, nil, nil, &argv, environ)
guard spawned == 0 else {
    FileHandle.standardError.write("quit-watch: could not start \(binary): \(spawned)\n".data(using: .utf8)!)
    exit(2)
}

var seen = false
var gone: Int64? = nil
var ended: Int64? = nil
let limit = Date().addingTimeInterval(180)
while Date() < limit {
    var status: Int32 = 0
    if waitpid(pid, &status, WNOHANG) == pid {
        ended = now()
        break
    }
    if onScreen(pid) {
        seen = true
        gone = nil
    } else if seen && gone == nil {
        gone = now()
    }
    usleep(5_000)
}
if ended == nil {
    kill(pid, SIGKILL)
}
print("window_gone \(gone.map(String.init) ?? (seen ? String(now()) : "none"))")
print("exit \(ended.map(String.init) ?? "none")")
