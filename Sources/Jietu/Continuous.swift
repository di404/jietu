import AppKit
import ScreenCaptureKit

/// 连续截图：区域选好后保持不变，每按一次快捷键截一张。
/// 截到的图先留在内存里，结束时再选择分别保存还是拼成一张台词长图。
final class ContinuousSession {
    private(set) static var current: ContinuousSession?

    private var region: CGRect
    private var screen: NSScreen
    private var border: BorderWindow
    private let hud: HUDWindow
    private var shootKey: UInt32?
    private var filterTask: Task<SCContentFilter, Error>?
    private var count = 0
    private var shots: [Int: CGImage] = [:]
    private var pending: [Int: Task<Void, Never>] = [:]

    static func toggle() {
        if let current { current.end() } else { start() }
    }

    private static func start() {
        OverlayController.begin(.pickRegion({ rect, screen in
            current = ContinuousSession(region: rect, screen: screen)
        }, cancel: {}))
    }

    private init(region: CGRect, screen: NSScreen) {
        self.region = region
        self.screen = screen
        border = BorderWindow(region: region)
        hud = HUDWindow()
        hud.onShoot = { [weak self] in self?.shoot() }
        hud.onReselect = { [weak self] in self?.reselect() }
        hud.onEnd = { [weak self] in self?.end() }
        hud.update(count: 0)
        show()
    }

    private func show() {
        hud.place(near: region, on: screen)
        border.orderFrontRegardless()
        hud.orderFrontRegardless()
        reloadShootKey()

        let windowIDs: Set<CGWindowID> = [CGWindowID(border.windowNumber), CGWindowID(hud.windowNumber)]
        let screen = screen
        filterTask = Task { @MainActor in
            let content = try await Capture.content(refresh: true)
            guard let display = Capture.display(for: screen, in: content) else { throw CaptureError.noDisplay }
            let ours = content.windows.filter { windowIDs.contains($0.windowID) }
            return SCContentFilter(display: display, excludingWindows: ours)
        }
    }

    private func hide() {
        HotKeyCenter.shared.unregister(shootKey)
        shootKey = nil
        border.orderOut(nil)
        hud.orderOut(nil)
    }

    /// 换一个区域继续截，已经截到的图保留
    private func reselect() {
        hide()
        OverlayController.begin(.pickRegion({ [weak self] rect, screen in
            guard let self else { return }
            self.region = rect
            self.screen = screen
            self.border = BorderWindow(region: rect)
            self.show()
        }, cancel: { [weak self] in self?.show() }))
    }

    func reloadShootKey() {
        HotKeyCenter.shared.unregister(shootKey)
        shootKey = nil
        if let key = HotKeyAction.shoot.key {
            shootKey = HotKeyCenter.shared.register(key) { [weak self] in self?.shoot() }
        }
        hud.update(count: count)
    }

    func shoot() {
        guard let filterTask else { return }
        count += 1
        let index = count
        hud.update(count: count)
        border.flash()
        let region = region, screen = screen
        pending[index] = Task { @MainActor [weak self] in
            do {
                let filter = try await filterTask.value
                let img = try await Capture.capture(filter: filter, rect: region, on: screen)
                self?.shots[index] = img
            } catch {
                Log.write("连续截图失败 \(error)")
                Toast.show("截图失败，请检查屏幕录制权限")
            }
            self?.pending[index] = nil
        }
    }

    func end() {
        hide()
        ContinuousSession.current = nil
        let screen = screen
        let waiting = Array(pending.values)
        Task { @MainActor in
            for t in waiting { await t.value }
            let frames = self.shots.sorted { $0.key < $1.key }.map(\.value)
            switch frames.count {
            case 0: break
            case 1:
                Output.saveToFolder(frames[0])
                Toast.show("已保存到截图文件夹", on: screen)
            default:
                FinishWindow.show(frames, on: screen)
            }
        }
    }
}

// MARK: - 区域边框

private final class BorderWindow: NSWindow {
    private let inset: CGFloat = 3
    private let borderView: BorderView

    init(region: CGRect) {
        let frame = region.insetBy(dx: -inset, dy: -inset)
        borderView = BorderView(frame: CGRect(origin: .zero, size: frame.size))
        super.init(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
        ignoresMouseEvents = true
        isReleasedWhenClosed = false
        level = .statusBar
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
        borderView.inset = inset
        contentView = borderView
    }

    func flash() {
        borderView.flashing = true
        borderView.needsDisplay = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.18) { [weak self] in
            self?.borderView.flashing = false
            self?.borderView.needsDisplay = true
        }
    }
}

private final class BorderView: NSView {
    var inset: CGFloat = 3
    var flashing = false

    override func draw(_ dirtyRect: NSRect) {
        // 边框画在选区外侧，不会进入截图
        let r = bounds.insetBy(dx: inset / 2, dy: inset / 2)
        let path = NSBezierPath(rect: r)
        path.lineWidth = inset
        if flashing {
            NSColor.white.setStroke()
            path.stroke()
        } else {
            NSColor(white: 0, alpha: 0.35).setStroke()
            path.stroke()
            accent.setStroke()
            path.setLineDash([6, 4], count: 2, phase: 0)
            path.stroke()
        }
    }
}

// MARK: - 悬浮控制条

private final class HUDWindow: NSPanel {
    var onShoot: () -> Void = {}
    var onReselect: () -> Void = {}
    var onEnd: () -> Void = {}
    private let hudView = HUDView()

    init() {
        super.init(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        isOpaque = false
        backgroundColor = .clear
        hasShadow = true
        level = .statusBar
        isMovableByWindowBackground = true
        isReleasedWhenClosed = false
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        hudView.owner = self
        contentView = hudView
    }

    override var canBecomeKey: Bool { false }

    func update(count: Int) {
        hudView.count = count
        hudView.relayout()
        var f = frame
        let size = hudView.frame.size
        f.origin.x += f.width - size.width
        f.size = size
        setFrame(f, display: true)
    }

    func place(near region: CGRect, on screen: NSScreen) {
        hudView.relayout()
        let size = hudView.frame.size
        let vf = screen.visibleFrame
        var x = region.maxX - size.width
        x = min(max(vf.minX + 6, x), vf.maxX - size.width - 6)
        var y = region.minY - size.height - 10
        if y < vf.minY + 6 {
            y = region.maxY + 10
            if y + size.height > vf.maxY - 6 { y = region.minY + 10 }
        }
        setFrame(CGRect(x: x, y: y, width: size.width, height: size.height), display: true)
    }
}

final class HUDView: NSView {
    fileprivate weak var owner: HUDWindow?
    var count = 0
    private enum Item { case shoot, reselect, end }
    private var frames: [(Item, CGRect)] = []
    private var labelRect = CGRect.zero
    private var hover: Item?
    private let h: CGFloat = 40

    private var labelText: String { "已截 \(count) 张" }
    private let labelAttrs: [NSAttributedString.Key: Any] = [
        .font: NSFont.monospacedDigitSystemFont(ofSize: 12.5, weight: .medium),
        .foregroundColor: NSColor(white: 0.92, alpha: 1),
    ]
    private var shootTitle: String { HotKeyAction.shoot.key.map { "截一张  \($0.display)" } ?? "截一张" }
    private let shootAttrs: [NSAttributedString.Key: Any] = [
        .font: NSFont.systemFont(ofSize: 12.5, weight: .semibold),
        .foregroundColor: NSColor.white,
    ]

    override init(frame: NSRect) {
        super.init(frame: frame)
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeAlways, .inVisibleRect], owner: self))
    }

    required init?(coder: NSCoder) { fatalError() }

    func relayout() {
        var x: CGFloat = 14
        let lw = ceil(("已截 000 张" as NSString).size(withAttributes: labelAttrs).width)
        labelRect = CGRect(x: x, y: 0, width: lw, height: h)
        x += lw + 8
        let sw = ceil((shootTitle as NSString).size(withAttributes: shootAttrs).width) + 24
        frames = [(.shoot, CGRect(x: x, y: 6, width: sw, height: h - 12))]
        x += sw + 6
        for item in [Item.reselect, .end] {
            frames.append((item, CGRect(x: x, y: 5, width: 32, height: h - 10)))
            x += 32
        }
        setFrameSize(CGSize(width: x + 6, height: h))
        removeAllToolTips()
        for (item, r) in frames { addToolTip(r, owner: self, userData: nil); _ = item }
        needsDisplay = true
    }

    @objc func view(_ view: NSView, stringForToolTip tag: NSView.ToolTipTag, point: NSPoint, userData data: UnsafeMutableRawPointer?) -> String {
        switch frames.first(where: { $0.1.contains(point) })?.0 {
        case .shoot: return "截取当前区域"
        case .reselect: return "重新选择区域"
        case .end: return HotKeyAction.continuous.key.map { "结束连续截图（\($0.display)）" } ?? "结束连续截图"
        case nil: return ""
        }
    }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    private func item(at p: CGPoint) -> Item? { frames.first { $0.1.contains(p) }?.0 }

    override func mouseMoved(with event: NSEvent) {
        let i = item(at: convert(event.locationInWindow, from: nil))
        if i != hover { hover = i; needsDisplay = true }
    }

    override func mouseExited(with event: NSEvent) { hover = nil; needsDisplay = true }

    override func mouseDown(with event: NSEvent) {
        guard let owner else { return }
        switch item(at: convert(event.locationInWindow, from: nil)) {
        case .shoot: owner.onShoot()
        case .reselect: owner.onReselect()
        case .end: owner.onEnd()
        case nil: window?.performDrag(with: event)
        }
    }

    override func draw(_ dirtyRect: NSRect) {
        let bg = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: 10, yRadius: 10)
        NSColor(white: 0.11, alpha: 0.96).setFill()
        bg.fill()
        NSColor(white: 1, alpha: 0.12).setStroke()
        bg.stroke()

        let ls = (labelText as NSString).size(withAttributes: labelAttrs)
        (labelText as NSString).draw(at: CGPoint(x: labelRect.minX, y: (h - ls.height) / 2), withAttributes: labelAttrs)

        for (item, r) in frames {
            switch item {
            case .shoot:
                (hover == .shoot ? accent.blended(withFraction: 0.15, of: .white)! : accent).setFill()
                NSBezierPath(roundedRect: r, xRadius: 6, yRadius: 6).fill()
                let s = (shootTitle as NSString).size(withAttributes: shootAttrs)
                (shootTitle as NSString).draw(at: CGPoint(x: r.midX - s.width / 2, y: r.midY - s.height / 2), withAttributes: shootAttrs)
            default:
                if hover == item {
                    NSColor(white: 1, alpha: 0.1).setFill()
                    NSBezierPath(roundedRect: r.insetBy(dx: 2, dy: 0), xRadius: 6, yRadius: 6).fill()
                }
                let name = item == .reselect ? "viewfinder" : "xmark"
                if let img = symbolImage(name, size: 14, color: NSColor(white: 0.92, alpha: 1)) {
                    let s = img.size
                    img.draw(in: CGRect(x: (r.midX - s.width / 2).rounded(), y: (r.midY - s.height / 2).rounded(), width: s.width, height: s.height))
                }
            }
        }
    }
}
