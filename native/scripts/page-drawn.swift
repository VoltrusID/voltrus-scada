// Fail when the page area of a console screenshot is blank: fewer than
// `min` percent of its pixels differ from its most common colour (the page
// background). The page area leaves out the top bar and the status bar.
// Usage: page-drawn <png> [min percent, default 1]
import CoreGraphics
import Foundation
import ImageIO

let args = CommandLine.arguments
guard args.count >= 2,
      let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: args[1]) as CFURL, nil),
      let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
else {
    FileHandle.standardError.write("usage: page-drawn <png> [min percent]\n".data(using: .utf8)!)
    exit(2)
}
let minPercent = args.count > 2 ? Double(args[2]) ?? 1 : 1
let (w, h) = (image.width, image.height)
var pixels = [UInt8](repeating: 0, count: w * h * 4)
let context = CGContext(data: &pixels, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4,
                        space: CGColorSpaceCreateDeviceRGB(),
                        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
context.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
// Rows in memory run from the top. The top bar is 38 pt and the status bar
// 26 pt of a 630 pt window: keep 10 % to 90 % of the height.
let rows = (h / 10)..<(h * 9 / 10)
var counts: [UInt32: Int] = [:]
for y in rows {
    for x in 0..<w {
        let i = (y * w + x) * 4
        let key = UInt32(pixels[i]) << 16 | UInt32(pixels[i + 1]) << 8 | UInt32(pixels[i + 2])
        counts[key, default: 0] += 1
    }
}
let total = rows.count * w
let background = counts.max { $0.value < $1.value }!
let bg = (Int(background.key >> 16), Int(background.key >> 8 & 0xff), Int(background.key & 0xff))
var differing = 0
for (key, count) in counts {
    let c = (Int(key >> 16), Int(key >> 8 & 0xff), Int(key & 0xff))
    if abs(c.0 - bg.0) + abs(c.1 - bg.1) + abs(c.2 - bg.2) > 24 { differing += count }
}
let percent = Double(differing) * 100 / Double(total)
print(String(format: "%@: %.2f %% of the page area drawn over the background", args[1], percent))
exit(percent >= minPercent ? 0 : 1)
