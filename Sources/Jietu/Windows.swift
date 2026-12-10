import AppKit

// MARK: - 钉图

final class PinWindow: NSPanel {
    private static var all: [PinWindow] = []
    private let image: CGImage
    private let aspect: CGFloat
    private var zoom: CGFloat = 1
    private let baseSize: CGSize

    static func show(_ image: CGImage, frame: CGRect) {
        let w = PinWindow(image: image, frame: frame)
        all.append(w)
        w.orderFrontRegardless()
        w.makeKey()
    }

    private init(image: CGImage, frame: CGRect) {
        self.image = image
        self.aspect = frame.width / max(1, frame.height)
        self.baseSize = frame.size
        super.init(contentRect: frame, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        level = .floating
        hasShadow = true
        isMovableByWindowBackground = true
        isReleasedWhenClosed = false
        backgroundColor = .clear
        isOpaque = false
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        let v = PinView(frame: CGRect(origin: .zero, size: frame.size))
        v.wantsLayer = true
        v.layer?.contents = image
        v.layer?.contentsGravity = .resize
        v.layer?.borderWidth = 1
        v.layer?.borderColor = NSColor(white: 0.5, alpha: 0.5).cgColor
        v.autoresizingMask = [.width, .height]
        v.owner = self
        contentView = v
    }

    override var canBecomeKey: Bool { true }

    override func keyDown(with event: NSEvent) {
        let cmd = event.modifierFlags.contains(.command)
        switch (event.keyCode, cmd) {
        case (53, _), (13, true): closePin()          // Esc, ⌘W
        case (8, true): Output.copy(image); Toast.show("已复制")   // ⌘C
        case (1, true): savePin()                     // ⌘S
        default: super.keyDown(with: event)
        }
    }

    override func scrollWheel(with event: NSEvent) {
        let delta = event.hasPreciseScrollingDeltas ? event.scrollingDeltaY * 0.01 : event.scrollingDeltaY * 0.06
        setZoom(zoom * (1 + delta), anchor: NSEvent.mouseLocation)
    }

    override func magnify(with event: NSEvent) {
        setZoom(zoom * (1 + event.magnification), anchor: NSEvent.mouseLocation)
    }

    private func setZoom(_ z: CGFloat, anchor: CGPoint) {
        let nz = min(max(z, 0.1), 8)
        let old = frame
        let size = CGSize(width: baseSize.width * nz, height: baseSize.width * nz / aspect)
        let fx = (anchor.x - old.minX) / old.width, fy = (anchor.y - old.minY) / old.height
        let origin = CGPoint(x: anchor.x - size.width * fx, y: anchor.y - size.height * fy)
        zoom = nz
        setFrame(CGRect(origin: origin, size: size).integral, display: true)
    }

    @objc func closePin() {
        orderOut(nil)
        PinWindow.all.removeAll { $0 === self }
    }

    @objc func copyPin() { Output.copy(image); Toast.show("已复制") }

    @objc func savePin() {
        Output.saveToFolder(image)
        Toast.show("已保存到截图文件夹")
    }

    @objc func resetZoom() { setZoom(1, anchor: CGPoint(x: frame.midX, y: frame.midY)) }

    fileprivate func contextMenu() -> NSMenu {
        let m = NSMenu()
        m.addItem(withTitle: "复制", action: #selector(copyPin), keyEquivalent: "c").target = self
        m.addItem(withTitle: "保存到截图文件夹", action: #selector(savePin), keyEquivalent: "s").target = self
        m.addItem(withTitle: "原始大小", action: #selector(resetZoom), keyEquivalent: "").target = self
        m.addItem(.separator())
        m.addItem(withTitle: "关闭", action: #selector(closePin), keyEquivalent: "w").target = self
        return m
    }
}

private final class PinView: NSView {
    weak var owner: PinWindow?
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func mouseDown(with event: NSEvent) {
        if event.clickCount == 2 { owner?.closePin(); return }
        window?.performDrag(with: event)
    }
    override func menu(for event: NSEvent) -> NSMenu? { owner?.contextMenu() }
}

// MARK: - 提示

enum Toast {
    private static var window: NSPanel?
    private static var hideWork: DispatchWorkItem?

    static func show(_ text: String, on screen: NSScreen? = nil) {
        let screen = screen ?? screenUnderMouse()
        let label = NSTextField(labelWithString: text)
        label.font = .systemFont(ofSize: 13, weight: .medium)
        label.textColor = .white
        label.sizeToFit()
        let size = CGSize(width: label.frame.width + 32, height: 36)

        let w = window ?? {
            let p = NSPanel(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
            p.level = .statusBar
            p.isOpaque = false
            p.backgroundColor = .clear
            p.ignoresMouseEvents = true
            p.hasShadow = true
            p.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
            window = p
            return p
        }()
        let bg = NSView(frame: CGRect(origin: .zero, size: size))
        bg.wantsLayer = true
        bg.layer?.backgroundColor = NSColor(white: 0.1, alpha: 0.92).cgColor
        bg.layer?.cornerRadius = 10
        label.setFrameOrigin(CGPoint(x: 16, y: (size.height - label.frame.height) / 2))
        bg.addSubview(label)
        w.contentView = bg
        let vf = screen.visibleFrame
        w.setFrame(CGRect(x: vf.midX - size.width / 2, y: vf.minY + 80, width: size.width, height: size.height), display: true)
        w.alphaValue = 1
        w.orderFrontRegardless()

        hideWork?.cancel()
        let work = DispatchWorkItem {
            NSAnimationContext.runAnimationGroup({ $0.duration = 0.25; w.animator().alphaValue = 0 }) { w.orderOut(nil) }
        }
        hideWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.4, execute: work)
    }
}
