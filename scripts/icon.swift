// Draws Resources/AppIcon.icns: swift -O scripts/icon.swift
// A window between crop marks, in pencil on paper like the sibling apps' icons.
import AppKit

/// 0...1, the same for the same place, so the icon never changes by itself.
func hash(_ x: Int, _ y: Int, _ seed: Int) -> Double {
    var h = UInt64(bitPattern: Int64(x &* 374_761_393 &+ y &* 668_265_263 &+ seed &* 974_634_777))
    h = (h ^ (h >> 13)) &* 1_274_126_177
    h ^= h >> 16
    return Double(h & 0xffff) / 65535
}

func noise(_ x: Double, _ y: Double, _ seed: Int) -> Double {
    let (i, j) = (floor(x), floor(y))
    let (u, v) = (x - i, y - j)
    let (s, t) = (u * u * (3 - 2 * u), v * v * (3 - 2 * v))
    let (a, b) = (Int(i), Int(j))
    let top = hash(a, b, seed) * (1 - s) + hash(a + 1, b, seed) * s
    let low = hash(a, b + 1, seed) * (1 - s) + hash(a + 1, b + 1, seed) * s
    return top * (1 - t) + low * t
}

func box(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat, _ r: CGFloat) -> CGPath {
    CGPath(
        roundedRect: CGRect(x: x, y: y, width: w, height: h), cornerWidth: r, cornerHeight: r,
        transform: nil)
}

func line(_ points: CGPoint...) -> CGPath {
    let p = CGMutablePath()
    p.addLines(between: points)
    return p
}

/// The four corners of a square around the middle.
func marks(_ half: CGFloat, _ arm: CGFloat, _ r: CGFloat) -> CGPath {
    let p = CGMutablePath()
    for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let (x, y) = (512 + sx * half, 512 + sy * half)
        p.move(to: CGPoint(x: x, y: y - sy * arm))
        p.addArc(
            tangent1End: CGPoint(x: x, y: y), tangent2End: CGPoint(x: x - sx * arm, y: y), radius: r)
        p.addLine(to: CGPoint(x: x - sx * arm, y: y))
    }
    return p
}

/// `bold`: for the sizes where a thin line and small parts would be lost.
func draw(bold: Bool) -> CGImage {
    let n = 1024
    let c = CGContext(
        data: nil, width: n, height: n, bitsPerComponent: 8, bytesPerRow: n * 4,
        space: CGColorSpace(name: CGColorSpace.sRGB)!,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    // y down, as in the drawing.
    c.translateBy(x: 0, y: 1024)
    c.scaleBy(x: 1, y: -1)
    c.setLineCap(.round)
    c.setLineJoin(.round)

    func fill(_ p: CGPath, _ gray: CGFloat, _ alpha: CGFloat = 1) {
        c.addPath(p)
        c.setFillColor(CGColor(gray: gray, alpha: alpha))
        c.fillPath()
    }
    func stroke(_ p: CGPath, _ w: CGFloat, _ gray: CGFloat, _ alpha: CGFloat = 1) {
        c.addPath(p)
        c.setLineWidth(w)
        c.setStrokeColor(CGColor(gray: gray, alpha: alpha))
        c.strokePath()
    }
    /// A thick pencil line: dark where the pencil went twice, at its edges.
    func pencil(_ p: CGPath, _ w: CGFloat) {
        stroke(p, w, 0.17)
        stroke(p, w - 5, 0.32)
        stroke(p, w - 8, 0.45)
    }

    // The plate macOS icons sit on: 824 of 1024, the rest is its margin.
    let plate = box(100, 100, 824, 824, 186)
    c.saveGState()
    c.setShadow(offset: CGSize(width: 0, height: -10), blur: 24, color: CGColor(gray: 0, alpha: 0.28))
    fill(plate, 0.99)
    c.restoreGState()

    // Lines the drawing was set up with.
    if !bold {
        stroke(box(131, 131, 762, 762, 160), 2, 0.55, 0.5)
        stroke(line(CGPoint(x: 190, y: 356), CGPoint(x: 838, y: 356)), 2, 0.5, 0.35)
        stroke(line(CGPoint(x: 190, y: 668), CGPoint(x: 838, y: 668)), 2, 0.5, 0.35)
        stroke(line(CGPoint(x: 324, y: 236), CGPoint(x: 324, y: 792)), 2, 0.5, 0.35)
        stroke(line(CGPoint(x: 700, y: 236), CGPoint(x: 700, y: 792)), 2, 0.5, 0.35)
    }
    pencil(box(110, 110, 804, 804, 177), bold ? 30 : 16)

    pencil(marks(272, bold ? 164 : 146, 60), bold ? 56 : 28)

    let window = bold ? box(346, 376, 332, 272, 52) : box(332, 364, 360, 296, 46)
    c.saveGState()
    c.setShadow(offset: CGSize(width: 0, height: -8), blur: 16, color: CGColor(gray: 0, alpha: 0.22))
    fill(window, 0.995)
    c.restoreGState()
    if !bold {
        c.saveGState()
        c.addPath(window)
        c.clip()
        fill(CGPath(rect: CGRect(x: 332, y: 364, width: 360, height: 80), transform: nil), 0.915)
        stroke(line(CGPoint(x: 332, y: 444), CGPoint(x: 692, y: 444)), 7, 0.40)
        c.restoreGState()
        for (i, gray) in [0.55, 0.62, 0.74].enumerated() {
            let dot = CGPath(
                ellipseIn: CGRect(x: 366 + CGFloat(i) * 42, y: 391, width: 27, height: 27),
                transform: nil)
            fill(dot, gray)
            stroke(dot, 6, 0.25)
        }
    }
    pencil(window, bold ? 42 : 19)

    // Grain: the pixels are moved a little, which roughens the lines, and the
    // paper shows through the pencil.
    let from = c.data!.assumingMemoryBound(to: UInt8.self)
    let out = CGContext(
        data: nil, width: n, height: n, bitsPerComponent: 8, bytesPerRow: n * 4,
        space: c.colorSpace!, bitmapInfo: c.bitmapInfo.rawValue)!
    let to = out.data!.assumingMemoryBound(to: UInt8.self)
    let edge = Double(n) - 1.001
    for y in 0..<n {
        for x in 0..<n {
            let (u, v) = (Double(x), Double(y))
            let sway = (noise(u / 160, v / 160, 1) - 0.5) * 2.4
            let dx = sway + (noise(u / 5, v / 5, 2) - 0.5) * 1.1
            let dy = -sway + (noise(u / 5, v / 5, 3) - 0.5) * 1.1
            // Between the four pixels there, or straight lines would get steps.
            let (px, py) = (min(max(u + dx, 0), edge), min(max(v + dy, 0), edge))
            let (l, t) = (Int(px), Int(py))
            let (fx, fy) = (px - Double(l), py - Double(t))
            func at(_ part: Int) -> Double {
                let p = (t * n + l) * 4 + part
                let top = Double(from[p]) * (1 - fx) + Double(from[p + 4]) * fx
                let low = Double(from[p + n * 4]) * (1 - fx) + Double(from[p + n * 4 + 4]) * fx
                return (top * (1 - fy) + low * fy) / 255
            }
            let (i, a) = ((y * n + x) * 4, at(3))
            guard a > 0 else { continue }
            let gray = at(0) / a
            let dark = 1 - gray
            // Fine tooth and the slant of the hand.
            let tooth = noise(u / 1.7, v / 1.7, 4) - 0.5
            let slant = noise((u + v) / 2.4, (u - v) / 15, 5) - 0.5
            let ink = gray + dark * (tooth * 0.42 + slant * 0.34)
            let paper = (noise(u / 2.6, v / 2.6, 6) - 0.5) * 0.022 * gray
            let value = min(max(ink + paper, 0), 1)
            // A trace of warmth, like the paper of the others.
            to[i] = UInt8(value * a * 255)
            to[i + 1] = UInt8(value * a * 253.5)
            to[i + 2] = UInt8(value * a * 251)
            to[i + 3] = UInt8(a * 255)
        }
    }
    return out.makeImage()!
}

let (fine, bold) = (draw(bold: false), draw(bold: true))

func png(_ size: Int) -> Data {
    let c = CGContext(
        data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0,
        space: fine.colorSpace!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    c.interpolationQuality = .high
    c.draw(size <= 64 ? bold : fine, in: CGRect(x: 0, y: 0, width: size, height: size))
    return NSBitmapImageRep(cgImage: c.makeImage()!).representation(using: .png, properties: [:])!
}

let set = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("AppIcon.iconset")
try? FileManager.default.removeItem(at: set)
try FileManager.default.createDirectory(at: set, withIntermediateDirectories: true)
for size in [16, 32, 128, 256, 512] {
    try png(size).write(to: set.appendingPathComponent("icon_\(size)x\(size).png"))
    try png(size * 2).write(to: set.appendingPathComponent("icon_\(size)x\(size)@2x.png"))
}
let pack = Process()
pack.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
pack.arguments = ["-c", "icns", set.path, "-o", "Resources/AppIcon.icns"]
try pack.run()
pack.waitUntilExit()
try FileManager.default.removeItem(at: set)
exit(pack.terminationStatus)
