// 生成应用图标：swift scripts/make_icon.swift <输出目录>
import AppKit

let out = CommandLine.arguments[1]
func render(_ px: Int) -> Data {
    let s = CGFloat(px)
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8, samplesPerPixel: 4,
                               hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let inset = s * 0.1
    let rect = CGRect(x: inset, y: inset, width: s - inset * 2, height: s - inset * 2)
    let path = NSBezierPath(roundedRect: rect, xRadius: rect.width * 0.225, yRadius: rect.width * 0.225)
    NSGradient(starting: NSColor(srgbRed: 0.27, green: 0.62, blue: 1, alpha: 1),
               ending: NSColor(srgbRed: 0.10, green: 0.36, blue: 0.92, alpha: 1))!.draw(in: path, angle: -90)
    // 取景框四角
    NSColor.white.setStroke()
    let f = rect.insetBy(dx: rect.width * 0.2, dy: rect.width * 0.2)
    let l = f.width * 0.28, w = max(1, s * 0.05)
    let corners = NSBezierPath()
    corners.lineWidth = w
    corners.lineCapStyle = .round
    corners.lineJoinStyle = .round
    for (p, dx, dy) in [(CGPoint(x: f.minX, y: f.maxY), 1.0, -1.0), (CGPoint(x: f.maxX, y: f.maxY), -1.0, -1.0),
                        (CGPoint(x: f.minX, y: f.minY), 1.0, 1.0), (CGPoint(x: f.maxX, y: f.minY), -1.0, 1.0)] {
        corners.move(to: CGPoint(x: p.x, y: p.y + dy * l))
        corners.line(to: p)
        corners.line(to: CGPoint(x: p.x + dx * l, y: p.y))
    }
    corners.stroke()
    let dot = f.insetBy(dx: f.width * 0.36, dy: f.width * 0.36)
    NSColor.white.setFill()
    NSBezierPath(ovalIn: dot).fill()
    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])!
}
let set = out + "/AppIcon.iconset"
try? FileManager.default.createDirectory(atPath: set, withIntermediateDirectories: true)
for base in [16, 32, 128, 256, 512] {
    try! render(base).write(to: URL(fileURLWithPath: "\(set)/icon_\(base)x\(base).png"))
    try! render(base * 2).write(to: URL(fileURLWithPath: "\(set)/icon_\(base)x\(base)@2x.png"))
}
