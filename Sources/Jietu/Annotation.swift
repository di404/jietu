import AppKit

enum Tool: CaseIterable {
    case rect, ellipse, arrow, pen, text, mosaic

    var symbol: String {
        switch self {
        case .rect: return "rectangle"
        case .ellipse: return "circle"
        case .arrow: return "arrow.up.right"
        case .pen: return "scribble"
        case .text: return "textformat"
        case .mosaic: return "checkerboard.rectangle"
        }
    }

    var tip: String {
        switch self {
        case .rect: return "矩形（1）"
        case .ellipse: return "椭圆（2）"
        case .arrow: return "箭头（3）"
        case .pen: return "画笔（4）"
        case .text: return "文字（5）"
        case .mosaic: return "马赛克（6）"
        }
    }
}

let palette: [NSColor] = [
    NSColor(srgbRed: 1.00, green: 0.23, blue: 0.19, alpha: 1),
    NSColor(srgbRed: 1.00, green: 0.80, blue: 0.00, alpha: 1),
    NSColor(srgbRed: 0.20, green: 0.78, blue: 0.35, alpha: 1),
    NSColor(srgbRed: 0.04, green: 0.52, blue: 1.00, alpha: 1),
    NSColor.white,
]

let accent = NSColor(srgbRed: 0.16, green: 0.55, blue: 1.0, alpha: 1)

let textFont = NSFont.systemFont(ofSize: 20, weight: .semibold)

struct Annotation {
    var tool: Tool
    var color: NSColor
    var points: [CGPoint]
    var text: String = ""

    var lineWidth: CGFloat { tool == .mosaic ? 20 : 3 }

    /// 起止点太近的图形视为误触
    var isMeaningful: Bool {
        switch tool {
        case .text: return !text.isEmpty
        case .pen, .mosaic: return points.count > 1
        default:
            guard let a = points.first, let b = points.last else { return false }
            return hypot(b.x - a.x, b.y - a.y) > 3
        }
    }

    /// 在视图坐标系中绘制。mosaicSource 为整屏的像素化图像，铺满 imageBounds。
    func draw(in ctx: CGContext, mosaicSource: CGImage?, imageBounds: CGRect) {
        guard let first = points.first else { return }
        let last = points.last ?? first
        ctx.saveGState()
        defer { ctx.restoreGState() }
        ctx.setStrokeColor(color.cgColor)
        ctx.setFillColor(color.cgColor)
        ctx.setLineWidth(lineWidth)
        ctx.setLineCap(.round)
        ctx.setLineJoin(.round)

        switch tool {
        case .rect:
            ctx.stroke(rectBetween(first, last))
        case .ellipse:
            ctx.strokeEllipse(in: rectBetween(first, last))
        case .arrow:
            drawArrow(ctx, from: first, to: last)
        case .pen:
            ctx.addLines(between: points)
            ctx.strokePath()
        case .mosaic:
            guard let mosaicSource else { return }
            ctx.addLines(between: points)
            ctx.replacePathWithStrokedPath()
            ctx.clip()
            ctx.interpolationQuality = .none
            ctx.draw(mosaicSource, in: imageBounds)
        case .text:
            let attrs: [NSAttributedString.Key: Any] = [.font: textFont, .foregroundColor: color]
            NSString(string: text).draw(at: first, withAttributes: attrs)
        }
    }

    private func drawArrow(_ ctx: CGContext, from a: CGPoint, to b: CGPoint) {
        let len = hypot(b.x - a.x, b.y - a.y)
        guard len > 0.5 else { return }
        let angle = atan2(b.y - a.y, b.x - a.x)
        let head = min(max(14, lineWidth * 5), len * 0.6)
        let spread: CGFloat = .pi / 7
        let base = CGPoint(x: b.x - cos(angle) * head * 0.8, y: b.y - sin(angle) * head * 0.8)
        ctx.move(to: a)
        ctx.addLine(to: base)
        ctx.strokePath()
        ctx.move(to: b)
        ctx.addLine(to: CGPoint(x: b.x - cos(angle - spread) * head, y: b.y - sin(angle - spread) * head))
        ctx.addLine(to: CGPoint(x: b.x - cos(angle + spread) * head, y: b.y - sin(angle + spread) * head))
        ctx.closePath()
        ctx.fillPath()
    }
}

func rectBetween(_ a: CGPoint, _ b: CGPoint) -> CGRect {
    CGRect(x: min(a.x, b.x), y: min(a.y, b.y), width: abs(a.x - b.x), height: abs(a.y - b.y))
}

func symbolImage(_ name: String, size: CGFloat = 15, color: NSColor) -> NSImage? {
    let config = NSImage.SymbolConfiguration(pointSize: size, weight: .regular)
        .applying(NSImage.SymbolConfiguration(paletteColors: [color]))
    return NSImage(systemSymbolName: name, accessibilityDescription: nil)?.withSymbolConfiguration(config)
}
