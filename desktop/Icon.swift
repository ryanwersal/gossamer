import AppKit

let folder = URL(fileURLWithPath: CommandLine.arguments[1])
try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)

func icon(_ size: Int) -> Data {
    let bitmap = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size,
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    defer { NSGraphicsContext.restoreGraphicsState() }
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
    let scale = CGFloat(size) / 1024
    NSGraphicsContext.current!.cgContext.scaleBy(x: scale, y: scale)
    let tile = NSBezierPath(
        roundedRect: NSRect(x: 100, y: 100, width: 824, height: 824), xRadius: 190, yRadius: 190)
    let navy = NSColor(srgbRed: 0.06, green: 0.09, blue: 0.25, alpha: 1)
    let ocean = NSColor(srgbRed: 0.02, green: 0.61, blue: 0.68, alpha: 1)
    NSGradient(starting: navy, ending: ocean)!.draw(in: tile, angle: 60)
    NSColor.white.withAlphaComponent(0.32).setStroke()
    tile.lineWidth = 5
    tile.stroke()
    let count = size <= 32 ? 5 : 18
    for i in 0...count {
        let t = CGFloat(i) / CGFloat(count)
        let path = NSBezierPath()
        path.move(to: CGPoint(x: 720, y: 681))
        path.curve(
            to: CGPoint(x: 280 + 86 * t, y: 430 - 93 * t),
            controlPoint1: CGPoint(x: 436 + 55 * t, y: 980 - 185 * t),
            controlPoint2: CGPoint(x: 45 + 346 * t, y: 690 - 152 * t))
        path.curve(
            to: CGPoint(x: 791 - 83 * t, y: 484),
            controlPoint1: CGPoint(x: 370 + 140 * t, y: 193 + 6 * t),
            controlPoint2: CGPoint(x: 710 - 115 * t, y: 106 + 168 * t))
        path.line(to: CGPoint(x: 530, y: 484))
        NSColor(srgbRed: 0.98 - t * 0.66, green: 1, blue: 0.94, alpha: 0.9).setStroke()
        path.lineWidth = size <= 32 ? 34 : 10
        path.lineJoinStyle = .round
        path.lineCapStyle = .round
        path.stroke()
    }
    NSColor.white.setFill()
    for point in [CGPoint(x: 720, y: 681), CGPoint(x: 530, y: 484)] {
        NSBezierPath(ovalIn: NSRect(x: point.x - 48, y: point.y - 48, width: 96, height: 96)).fill()
    }
    return bitmap.representation(using: .png, properties: [:])!
}

for size in [16, 32, 128, 256, 512] {
    for factor in [1, 2] {
        let name = "icon_\(size)x\(size)" + (factor == 2 ? "@2x" : "") + ".png"
        try icon(size * factor).write(to: folder.appendingPathComponent(name))
    }
}
