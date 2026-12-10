import AppKit

enum BarItem: Equatable {
    case tool(Tool), color(Int), undo, pin, save, copy, cancel, start, separator

    var symbol: String? {
        switch self {
        case .tool(let t): return t.symbol
        case .undo: return "arrow.uturn.backward"
        case .pin: return "pin"
        case .save: return "square.and.arrow.down"
        case .copy: return "checkmark"
        case .cancel: return "xmark"
        default: return nil
        }
    }

    var tip: String? {
        switch self {
        case .tool(let t): return t.tip
        case .color: return "颜色"
        case .undo: return "撤销（⌘Z）"
        case .pin: return "钉在桌面（P）"
        case .save: return "保存到截图文件夹（⌘S）"
        case .copy: return "复制并完成（回车）"
        case .cancel: return "取消（Esc）"
        case .start: return "确定区域（回车）"
        case .separator: return nil
        }
    }
}

final class ToolbarView: NSView {
    static let startTitle = "开始连续截图"

    let items: [BarItem]
    var onAction: (BarItem) -> Void = { _ in }
    var isSelected: (BarItem) -> Bool = { _ in false }
    var isEnabled: (BarItem) -> Bool = { _ in true }

    private var frames: [CGRect] = []
    private var hover: Int?
    private let height: CGFloat = 40
    private let pad: CGFloat = 5

    private let startAttrs: [NSAttributedString.Key: Any] = [
        .font: NSFont.systemFont(ofSize: 13, weight: .semibold),
        .foregroundColor: NSColor.white,
    ]

    init(items: [BarItem]) {
        self.items = items
        super.init(frame: .zero)
        var x = pad
        for item in items {
            let w: CGFloat
            switch item {
            case .separator: w = 11
            case .color: w = 24
            case .start: w = (Self.startTitle as NSString).size(withAttributes: startAttrs).width + 28
            default: w = 34
            }
            frames.append(CGRect(x: x, y: pad, width: w, height: height - pad * 2))
            x += w
        }
        setFrameSize(CGSize(width: x + pad, height: height))
        for (i, item) in items.enumerated() where item.tip != nil {
            addToolTip(frames[i], owner: self, userData: nil)
        }
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeAlways, .inVisibleRect], owner: self))
    }

    required init?(coder: NSCoder) { fatalError() }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    private func index(at p: CGPoint) -> Int? {
        frames.firstIndex { $0.contains(p) }.flatMap { items[$0] == .separator ? nil : $0 }
    }

    override func mouseMoved(with event: NSEvent) {
        let h = index(at: convert(event.locationInWindow, from: nil))
        if h != hover { hover = h; needsDisplay = true }
        NSCursor.arrow.set()
    }

    override func mouseExited(with event: NSEvent) {
        hover = nil
        needsDisplay = true
    }

    override func mouseDown(with event: NSEvent) {
        guard let i = index(at: convert(event.locationInWindow, from: nil)), isEnabled(items[i]) else { return }
        onAction(items[i])
        needsDisplay = true
    }

    override func mouseDragged(with event: NSEvent) {}
    override func mouseUp(with event: NSEvent) {}

    @objc func view(_ view: NSView, stringForToolTip tag: NSView.ToolTipTag, point: NSPoint, userData data: UnsafeMutableRawPointer?) -> String {
        frames.firstIndex { $0.contains(point) }.flatMap { items[$0].tip } ?? ""
    }

    override func draw(_ dirtyRect: NSRect) {
        let bg = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 9, yRadius: 9)
        NSColor(white: 0.11, alpha: 0.96).setFill()
        bg.fill()
        NSColor(white: 1, alpha: 0.12).setStroke()
        bg.lineWidth = 1
        bg.stroke()

        for (i, item) in items.enumerated() {
            let f = frames[i]
            let enabled = isEnabled(item)
            let selected = isSelected(item)
            switch item {
            case .separator:
                NSColor(white: 1, alpha: 0.14).setFill()
                NSRect(x: f.midX - 0.5, y: f.minY + 6, width: 1, height: f.height - 12).fill()
            case .color(let ci):
                let d: CGFloat = 14
                let circle = CGRect(x: f.midX - d / 2, y: f.midY - d / 2, width: d, height: d)
                if selected {
                    NSColor.white.setStroke()
                    let ring = NSBezierPath(ovalIn: circle.insetBy(dx: -3, dy: -3))
                    ring.lineWidth = 1.5
                    ring.stroke()
                }
                palette[ci].setFill()
                NSBezierPath(ovalIn: circle).fill()
            case .start:
                let pill = NSBezierPath(roundedRect: f.insetBy(dx: 3, dy: 1), xRadius: 6, yRadius: 6)
                (hover == i ? accent.blended(withFraction: 0.15, of: .white)! : accent).setFill()
                pill.fill()
                let s = (Self.startTitle as NSString).size(withAttributes: startAttrs)
                (Self.startTitle as NSString).draw(at: CGPoint(x: f.midX - s.width / 2, y: f.midY - s.height / 2), withAttributes: startAttrs)
            default:
                if selected || (hover == i && enabled) {
                    (selected ? accent.withAlphaComponent(0.28) : NSColor(white: 1, alpha: 0.1)).setFill()
                    NSBezierPath(roundedRect: f.insetBy(dx: 2, dy: 0), xRadius: 6, yRadius: 6).fill()
                }
                var color = NSColor(white: 0.92, alpha: 1)
                if item == .copy { color = NSColor(srgbRed: 0.30, green: 0.85, blue: 0.45, alpha: 1) }
                if selected { color = NSColor(srgbRed: 0.45, green: 0.72, blue: 1, alpha: 1) }
                if !enabled { color = NSColor(white: 1, alpha: 0.3) }
                if let name = item.symbol, let img = symbolImage(name, size: item == .copy ? 16 : 15, color: color) {
                    let s = img.size
                    img.draw(in: CGRect(x: (f.midX - s.width / 2).rounded(), y: (f.midY - s.height / 2).rounded(), width: s.width, height: s.height))
                }
            }
        }
    }
}
