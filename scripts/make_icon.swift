// 生成应用图标和菜单栏（托盘）图标，在仓库根目录运行：swift scripts/make_icon.swift <应用图标的输出目录>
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

// 菜单栏（托盘）图标：和应用图标是同一个图形。在仓库根目录运行时写到 rust/assets，
// 格式是不带文件头的 RGBA 像素（未预乘），程序里直接嵌入。
// frame 是取景框线条中心的范围，arm 是每个角的边长，单位都是像素。
func tray(_ px: Int, frame f: CGRect, arm: CGFloat, width: CGFloat, dot: CGFloat, color: NSColor, background: Bool, to path: String) {
    let ctx = CGContext(data: nil, width: px, height: px, bitsPerComponent: 8, bytesPerRow: px * 4,
                        space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: false)
    if background {
        let rect = CGRect(x: 0, y: 0, width: px, height: px)
        NSGradient(starting: NSColor(srgbRed: 0.27, green: 0.62, blue: 1, alpha: 1),
                   ending: NSColor(srgbRed: 0.10, green: 0.36, blue: 0.92, alpha: 1))!
            .draw(in: NSBezierPath(roundedRect: rect, xRadius: rect.width * 0.225, yRadius: rect.width * 0.225), angle: -90)
    }
    color.set()
    let corners = NSBezierPath()
    corners.lineWidth = width
    corners.lineCapStyle = .round
    corners.lineJoinStyle = .round
    for (x, dx) in [(f.minX, 1.0), (f.maxX, -1.0)] {
        for (y, dy) in [(f.minY, 1.0), (f.maxY, -1.0)] {
            corners.move(to: CGPoint(x: x, y: y + dy * arm))
            corners.line(to: CGPoint(x: x, y: y))
            corners.line(to: CGPoint(x: x + dx * arm, y: y))
        }
    }
    corners.stroke()
    NSBezierPath(ovalIn: CGRect(x: f.midX - dot / 2, y: f.midY - dot / 2, width: dot, height: dot)).fill()
    var bytes = [UInt8](Data(bytes: ctx.data!, count: px * px * 4))
    for i in stride(from: 0, to: bytes.count, by: 4) where bytes[i + 3] > 0 {
        for c in 0..<3 { bytes[i + c] = UInt8(min(255, (Int(bytes[i + c]) * 255 + Int(bytes[i + 3]) / 2) / Int(bytes[i + 3]))) }
    }
    try! Data(bytes).write(to: URL(fileURLWithPath: path))
}
// macOS 菜单栏：18 点画布的 2 倍图，线宽 1.5 点，与系统图标一致。由系统按菜单栏深浅上色
tray(36, frame: CGRect(x: 4.5, y: 4.5, width: 27, height: 27), arm: 7.5, width: 3, dot: 9,
     color: .black, background: false, to: "rust/assets/tray-template-36.rgba")
// Windows 和 Linux 托盘：彩色图标
tray(32, frame: CGRect(x: 7.5, y: 7.5, width: 17, height: 17), arm: 4.5, width: 3, dot: 6,
     color: .white, background: true, to: "rust/assets/tray-color-32.rgba")
