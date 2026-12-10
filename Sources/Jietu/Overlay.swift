import AppKit
import CoreImage

final class OverlayWindow: NSWindow {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }
}

/// 截图遮罩：先冻结所有屏幕画面，再在每块屏幕上盖一个窗口让用户框选。
final class OverlayController {
    enum Mode {
        case edit
        case pickRegion((CGRect, NSScreen) -> Void, cancel: () -> Void)

        /// 选区没有完成（按了 Esc、没有权限或截屏失败）
        func cancel() {
            if case .pickRegion(_, let cancel) = self { cancel() }
        }
    }

    private(set) static var current: OverlayController?
    private static var starting = false

    let mode: Mode
    /// 选区已经交给调用方，关闭时不再算作取消
    private var picked = false
    private var windows: [OverlayWindow] = []
    private(set) var views: [OverlayView] = []
    weak var activeView: OverlayView?

    static func begin(_ mode: Mode) {
        if let current {
            // 再按一次快捷键：把焦点给回遮罩
            current.windows.first?.makeKeyAndOrderFront(nil)
            mode.cancel()
            return
        }
        guard !starting else { mode.cancel(); return }
        Log.write("开始截图，权限=\(Capture.hasPermission)")
        guard Capture.hasPermission else {
            CGRequestScreenCaptureAccess()
            showPermissionAlert()
            mode.cancel()
            return
        }
        starting = true
        let screens = NSScreen.screens
        let windowFrames = visibleWindowFrames()
        Task { @MainActor in
            defer { starting = false }
            var shots: [Int: CGImage] = [:]
            do {
                for (i, s) in screens.enumerated() {
                    shots[i] = try await Capture.captureScreen(s)
                }
            } catch {
                Log.write("截屏失败 \(error)")
                Capture.invalidate()
                reportCaptureError(error)
                mode.cancel()
                return
            }
            let c = OverlayController(mode: mode)
            current = c
            c.show(screens: screens, shots: shots, windowFrames: windowFrames)
        }
    }

    init(mode: Mode) { self.mode = mode }

    private func show(screens: [NSScreen], shots: [Int: CGImage], windowFrames: [CGRect]) {
        let mouseScreen = screenUnderMouse()
        var keyWindow: OverlayWindow?
        for (i, screen) in screens.enumerated() {
            guard let img = shots[i] else { continue }
            let w = OverlayWindow(contentRect: screen.frame, styleMask: .borderless, backing: .buffered, defer: false)
            w.level = .screenSaver
            w.isOpaque = true
            w.backgroundColor = .black
            w.hasShadow = false
            w.isReleasedWhenClosed = false
            w.acceptsMouseMovedEvents = true
            w.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
            w.animationBehavior = .none

            let container = NSView(frame: CGRect(origin: .zero, size: screen.frame.size))
            container.wantsLayer = true
            container.layer?.contents = img
            container.layer?.contentsGravity = .resize
            container.layer?.magnificationFilter = .nearest

            let local = windowFrames.compactMap { r -> CGRect? in
                let lr = r.offsetBy(dx: -screen.frame.minX, dy: -screen.frame.minY)
                let clipped = lr.intersection(CGRect(origin: .zero, size: screen.frame.size))
                return clipped.isNull || clipped.width < 20 || clipped.height < 20 ? nil : clipped
            }
            let view = OverlayView(frame: container.bounds, controller: self, screen: screen, image: img, windowRects: local)
            view.autoresizingMask = [.width, .height]
            container.addSubview(view)
            w.contentView = container
            w.setFrame(screen.frame, display: false)
            w.orderFrontRegardless()
            windows.append(w)
            views.append(view)
            if screen == mouseScreen { keyWindow = w }
        }
        NSApp.activate(ignoringOtherApps: true)
        let kw = keyWindow ?? windows.first
        kw?.makeKeyAndOrderFront(nil)
        if let v = kw?.contentView?.subviews.first { kw?.makeFirstResponder(v) }
        NSCursor.crosshair.set()
        for v in views { v.refreshHover() }
    }

    func setActive(_ view: OverlayView) {
        guard activeView !== view else { return }
        activeView = view
        for v in views where v !== view { v.reset() }
        view.window?.makeKeyAndOrderFront(nil)
        view.window?.makeFirstResponder(view)
    }

    func close() {
        for w in windows { w.orderOut(nil) }
        windows.removeAll()
        views.removeAll()
        OverlayController.current = nil
        NSCursor.arrow.set()
        if !picked { mode.cancel() }
        picked = true
    }

    func pick() { picked = true }
}

final class OverlayView: NSView, NSTextFieldDelegate {
    unowned let controller: OverlayController
    let screen: NSScreen
    let image: CGImage
    let scale: CGFloat
    let windowRects: [CGRect]

    private enum Phase { case idle, creating(CGPoint), selected }
    private enum Handle: CaseIterable { case n, s, e, w, ne, nw, se, sw }
    private enum Drag { case none, move(CGPoint, CGRect), resize(Handle, CGRect), annotate }

    private var phase = Phase.idle
    private var drag = Drag.none
    private var selection: CGRect?
    private var hoverRect: CGRect?
    private var mouse = CGPoint(x: -1000, y: -1000)
    private var annotations: [Annotation] = []
    private var current: Annotation?
    private var tool: Tool?
    private var colorIndex = 0
    private var textField: NSTextField?
    private var toolbar: ToolbarView!
    private lazy var pixelated: CGImage? = makePixelated()

    private var isEditMode: Bool { if case .edit = controller.mode { return true } else { return false } }

    init(frame: CGRect, controller: OverlayController, screen: NSScreen, image: CGImage, windowRects: [CGRect]) {
        self.controller = controller
        self.screen = screen
        self.image = image
        self.scale = CGFloat(image.width) / frame.width
        self.windowRects = windowRects
        super.init(frame: frame)

        let items: [BarItem]
        if isEditMode {
            items = Tool.allCases.map { .tool($0) } + [.separator]
                + palette.indices.map { .color($0) } + [.separator, .undo, .separator, .pin, .save, .cancel, .copy]
        } else {
            items = [.cancel, .start]
        }
        toolbar = ToolbarView(items: items)
        toolbar.isHidden = true
        toolbar.onAction = { [unowned self] in self.perform($0) }
        toolbar.isSelected = { [unowned self] item in
            switch item {
            case .tool(let t): return t == self.tool
            case .color(let i): return i == self.colorIndex
            default: return false
            }
        }
        toolbar.isEnabled = { [unowned self] item in item == .undo ? !self.annotations.isEmpty : true }
        addSubview(toolbar)
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseMoved, .activeAlways, .inVisibleRect, .mouseEnteredAndExited], owner: self))
    }

    required init?(coder: NSCoder) { fatalError() }

    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    // MARK: - 状态

    func reset() {
        commitText()
        phase = .idle
        drag = .none
        selection = nil
        annotations.removeAll()
        current = nil
        tool = nil
        hoverRect = nil
        mouse = CGPoint(x: -1000, y: -1000)
        toolbar.isHidden = true
        needsDisplay = true
    }

    func refreshHover() {
        guard let w = window else { return }
        let p = convert(w.mouseLocationOutsideOfEventStream, from: nil)
        if bounds.contains(p) {
            mouse = p
            updateHover(p)
        }
        needsDisplay = true
    }

    private func updateHover(_ p: CGPoint) {
        guard case .idle = phase else { return }
        if let active = controller.activeView, active !== self { hoverRect = nil; return }
        hoverRect = windowRects.first { $0.contains(p) } ?? bounds
    }

    private func snap(_ r: CGRect) -> CGRect {
        let s = scale
        let x0 = (r.minX * s).rounded() / s, y0 = (r.minY * s).rounded() / s
        let x1 = (r.maxX * s).rounded() / s, y1 = (r.maxY * s).rounded() / s
        return CGRect(x: x0, y: y0, width: x1 - x0, height: y1 - y0).intersection(bounds)
    }

    // MARK: - 鼠标

    override func mouseEntered(with event: NSEvent) {
        if controller.activeView == nil { window?.makeKeyAndOrderFront(nil); window?.makeFirstResponder(self) }
    }

    override func mouseMoved(with event: NSEvent) {
        let p = convert(event.locationInWindow, from: nil)
        mouse = p
        updateHover(p)
        updateCursor(p)
        needsDisplay = true
    }

    override func mouseDown(with event: NSEvent) {
        let p = convert(event.locationInWindow, from: nil)
        mouse = p
        commitText()
        controller.setActive(self)

        if event.clickCount == 2, case .selected = phase, let sel = selection, sel.contains(p), tool == nil || tool == .text {
            primaryAction()
            return
        }

        switch phase {
        case .idle, .creating:
            phase = .creating(p)
            selection = nil
        case .selected:
            guard let sel = selection else { return }
            if let h = handle(at: p, in: sel) {
                drag = .resize(h, sel)
                toolbar.isHidden = true
            } else if let tool, sel.contains(p) {
                if tool == .text {
                    beginText(at: p)
                } else {
                    current = Annotation(tool: tool, color: palette[colorIndex], points: [p])
                    drag = .annotate
                }
            } else if sel.contains(p) {
                drag = .move(p, sel)
                toolbar.isHidden = true
                NSCursor.closedHand.set()
            } else if annotations.isEmpty && tool == nil {
                phase = .creating(p)
                selection = nil
                toolbar.isHidden = true
            }
        }
        needsDisplay = true
    }

    override func mouseDragged(with event: NSEvent) {
        let p = convert(event.locationInWindow, from: nil)
        mouse = p
        switch phase {
        case .creating(let start):
            let r = rectBetween(start, p)
            selection = r.width >= 2 || r.height >= 2 ? snap(r) : nil
        case .selected:
            switch drag {
            case .move(let start, let orig):
                var r = orig.offsetBy(dx: p.x - start.x, dy: p.y - start.y)
                r.origin.x = min(max(0, r.minX), bounds.width - r.width)
                r.origin.y = min(max(0, r.minY), bounds.height - r.height)
                selection = snap(r)
            case .resize(let h, let orig):
                selection = snap(resized(orig, handle: h, to: p))
            case .annotate:
                guard var a = current else { break }
                if a.tool == .pen || a.tool == .mosaic {
                    a.points.append(p)
                } else {
                    var end = p
                    if event.modifierFlags.contains(.shift) { end = constrained(from: a.points[0], to: p, tool: a.tool) }
                    a.points = [a.points[0], end]
                }
                current = a
            case .none: break
            }
        case .idle: break
        }
        needsDisplay = true
    }

    override func mouseUp(with event: NSEvent) {
        switch phase {
        case .creating:
            if selection == nil || selection!.width < 3 || selection!.height < 3 {
                selection = hoverRect.map(snap)
            }
            if selection != nil {
                phase = .selected
                hoverRect = nil
            } else {
                phase = .idle
            }
        case .selected:
            if case .annotate = drag, let a = current, a.isMeaningful { annotations.append(a) }
            current = nil
        case .idle: break
        }
        drag = .none
        layoutToolbar()
        updateCursor(convert(event.locationInWindow, from: nil))
        needsDisplay = true
    }

    override func rightMouseDown(with event: NSEvent) {
        if case .idle = phase { controller.close() } else {
            reset()
            controller.activeView = nil
            refreshHover()
        }
    }

    private func updateCursor(_ p: CGPoint) {
        if toolbar.isHidden == false, toolbar.frame.contains(p) { NSCursor.arrow.set(); return }
        guard case .selected = phase, let sel = selection else { NSCursor.crosshair.set(); return }
        if let h = handle(at: p, in: sel) {
            switch h {
            case .e, .w: NSCursor.resizeLeftRight.set()
            case .n, .s: NSCursor.resizeUpDown.set()
            default: NSCursor.crosshair.set()
            }
        } else if sel.contains(p) {
            if let tool { (tool == .text ? NSCursor.iBeam : NSCursor.crosshair).set() } else { NSCursor.openHand.set() }
        } else {
            NSCursor.arrow.set()
        }
    }

    private func handlePoints(_ r: CGRect) -> [(Handle, CGPoint)] {
        [(.n, CGPoint(x: r.midX, y: r.maxY)), (.s, CGPoint(x: r.midX, y: r.minY)),
         (.e, CGPoint(x: r.maxX, y: r.midY)), (.w, CGPoint(x: r.minX, y: r.midY)),
         (.ne, CGPoint(x: r.maxX, y: r.maxY)), (.nw, CGPoint(x: r.minX, y: r.maxY)),
         (.se, CGPoint(x: r.maxX, y: r.minY)), (.sw, CGPoint(x: r.minX, y: r.minY))]
    }

    private func handle(at p: CGPoint, in r: CGRect) -> Handle? {
        for (h, c) in handlePoints(r) where abs(p.x - c.x) <= 6 && abs(p.y - c.y) <= 6 { return h }
        // 边线本身也可以拖动
        let tol: CGFloat = 4
        if abs(p.x - r.minX) <= tol, p.y > r.minY, p.y < r.maxY { return .w }
        if abs(p.x - r.maxX) <= tol, p.y > r.minY, p.y < r.maxY { return .e }
        if abs(p.y - r.minY) <= tol, p.x > r.minX, p.x < r.maxX { return .s }
        if abs(p.y - r.maxY) <= tol, p.x > r.minX, p.x < r.maxX { return .n }
        return nil
    }

    private func resized(_ r: CGRect, handle h: Handle, to p: CGPoint) -> CGRect {
        var x0 = r.minX, x1 = r.maxX, y0 = r.minY, y1 = r.maxY
        switch h {
        case .n: y1 = p.y
        case .s: y0 = p.y
        case .e: x1 = p.x
        case .w: x0 = p.x
        case .ne: x1 = p.x; y1 = p.y
        case .nw: x0 = p.x; y1 = p.y
        case .se: x1 = p.x; y0 = p.y
        case .sw: x0 = p.x; y0 = p.y
        }
        return rectBetween(CGPoint(x: x0, y: y0), CGPoint(x: x1, y: y1)).intersection(bounds)
    }

    /// 按住 Shift：矩形/椭圆变正方形/正圆，箭头吸附到 45° 方向
    private func constrained(from a: CGPoint, to p: CGPoint, tool: Tool) -> CGPoint {
        let dx = p.x - a.x, dy = p.y - a.y
        if tool == .arrow {
            let angle = (atan2(dy, dx) / (.pi / 4)).rounded() * (.pi / 4)
            let len = hypot(dx, dy)
            return CGPoint(x: a.x + cos(angle) * len, y: a.y + sin(angle) * len)
        }
        let d = max(abs(dx), abs(dy))
        return CGPoint(x: a.x + (dx < 0 ? -d : d), y: a.y + (dy < 0 ? -d : d))
    }

    // MARK: - 键盘

    override func keyDown(with event: NSEvent) {
        let cmd = event.modifierFlags.contains(.command)
        let chars = event.charactersIgnoringModifiers?.lowercased() ?? ""
        switch event.keyCode {
        case 53: controller.close(); return                         // Esc
        case 36, 76: primaryAction(); return                        // 回车
        case 123, 124, 125, 126: nudge(event); return               // 方向键
        default: break
        }
        if cmd {
            switch chars {
            case "z": undo()
            case "c": if case .selected = phase { perform(.copy) } else { copyColor() }
            case "s": if case .selected = phase, isEditMode { perform(.save) }
            case "w", "q": controller.close()
            default: break
            }
            return
        }
        guard case .selected = phase, isEditMode else {
            if chars == "c" { copyColor() }
            return
        }
        if let n = Int(chars), n >= 1, n <= Tool.allCases.count {
            perform(.tool(Tool.allCases[n - 1]))
        } else if chars == "p" {
            perform(.pin)
        }
    }

    /// 方向键微调选区位置，按住 Shift 调整大小
    private func nudge(_ event: NSEvent) {
        guard case .selected = phase, var r = selection, annotations.isEmpty else { return }
        let step = 1 / scale
        var dx: CGFloat = 0, dy: CGFloat = 0
        switch event.keyCode {
        case 123: dx = -step
        case 124: dx = step
        case 125: dy = -step
        default: dy = step
        }
        if event.modifierFlags.contains(.shift) {
            r.size.width = max(step, r.width + dx)
            r.origin.y += dy; r.size.height = max(step, r.height - dy)
        } else {
            r = r.offsetBy(dx: dx, dy: dy)
        }
        selection = snap(r)
        layoutToolbar()
        needsDisplay = true
    }

    private func copyColor() {
        guard let c = pixelColor(at: mouse) else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(c.hex, forType: .string)
        controller.close()
        Toast.show("已复制颜色 \(c.hex)")
    }

    // MARK: - 动作

    private func perform(_ item: BarItem) {
        commitText()
        switch item {
        case .tool(let t):
            tool = (tool == t) ? nil : t
        case .color(let i):
            colorIndex = i
        case .undo:
            undo()
        case .cancel:
            controller.close()
        case .copy:
            guard let img = render() else { return }
            controller.close()
            Output.copy(img)
        case .save:
            guard let img = render() else { return }
            controller.close()
            Output.saveToFolder(img)
            Toast.show("已保存到截图文件夹")
        case .pin:
            guard let img = render(), let sel = selection else { return }
            let global = sel.offsetBy(dx: screen.frame.minX, dy: screen.frame.minY)
            controller.close()
            PinWindow.show(img, frame: global)
        case .start:
            guard let sel = selection, case .pickRegion(let done, _) = controller.mode else { return }
            let global = sel.offsetBy(dx: screen.frame.minX, dy: screen.frame.minY)
            let s = screen
            controller.pick()
            controller.close()
            done(global, s)
        case .separator:
            break
        }
        toolbar.needsDisplay = true
        needsDisplay = true
    }

    private func primaryAction() {
        guard case .selected = phase else {
            // 尚未框选时回车：选中当前悬停的窗口/屏幕
            if let h = hoverRect {
                controller.setActive(self)
                selection = snap(h)
                phase = .selected
                hoverRect = nil
                layoutToolbar()
                needsDisplay = true
            }
            return
        }
        perform(isEditMode ? .copy : .start)
    }

    private func undo() {
        guard !annotations.isEmpty else { return }
        annotations.removeLast()
        toolbar.needsDisplay = true
        needsDisplay = true
    }

    // MARK: - 文字

    private func beginText(at p: CGPoint) {
        let h = ceil(textFont.ascender - textFont.descender + textFont.leading) + 6
        let field = NSTextField(frame: CGRect(x: p.x - 2, y: p.y - h / 2, width: 40, height: h))
        field.isBordered = false
        field.drawsBackground = false
        field.focusRingType = .none
        field.font = textFont
        field.textColor = palette[colorIndex]
        field.delegate = self
        field.cell?.isScrollable = false
        field.cell?.wraps = false
        addSubview(field)
        textField = field
        window?.makeFirstResponder(field)
    }

    func controlTextDidChange(_ obj: Notification) {
        guard let f = textField else { return }
        let w = (f.stringValue as NSString).size(withAttributes: [.font: textFont]).width + 20
        f.setFrameSize(CGSize(width: max(40, w), height: f.frame.height))
    }

    func controlTextDidEndEditing(_ obj: Notification) {
        commitText()
        window?.makeFirstResponder(self)
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
        if sel == #selector(NSResponder.cancelOperation(_:)) {
            textField?.removeFromSuperview()
            textField = nil
            window?.makeFirstResponder(self)
            return true
        }
        return false
    }

    private func commitText() {
        guard let f = textField else { return }
        textField = nil
        let text = f.stringValue
        // NSTextField 的文字相对边框有 2pt 的内边距
        let lineH = textFont.ascender - textFont.descender + textFont.leading
        let origin = CGPoint(x: f.frame.minX + 2, y: f.frame.minY + (f.frame.height - lineH) / 2)
        f.removeFromSuperview()
        if !text.isEmpty {
            annotations.append(Annotation(tool: .text, color: f.textColor ?? palette[colorIndex], points: [origin], text: text))
            toolbar.needsDisplay = true
        }
        needsDisplay = true
    }

    // MARK: - 导出

    func render() -> CGImage? {
        guard let sel = selection, sel.width > 0, sel.height > 0 else { return nil }
        let px = CGRect(x: sel.minX * scale, y: (bounds.height - sel.maxY) * scale,
                        width: sel.width * scale, height: sel.height * scale).integral
        guard let crop = image.cropping(to: px) else { return nil }
        if annotations.isEmpty { return crop }
        guard let ctx = CGContext(data: nil, width: crop.width, height: crop.height, bitsPerComponent: 8, bytesPerRow: 0,
                                  space: crop.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB)!,
                                  bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        else { return crop }
        ctx.draw(crop, in: CGRect(x: 0, y: 0, width: crop.width, height: crop.height))
        ctx.scaleBy(x: scale, y: scale)
        ctx.translateBy(x: -sel.minX, y: -sel.minY)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: false)
        for a in annotations { a.draw(in: ctx, mosaicSource: pixelated, imageBounds: bounds) }
        NSGraphicsContext.restoreGraphicsState()
        return ctx.makeImage()
    }

    private func makePixelated() -> CGImage? {
        let ci = CIImage(cgImage: image)
        let out = ci.clampedToExtent()
            .applyingFilter("CIPixellate", parameters: [kCIInputScaleKey: 9 * scale, kCIInputCenterKey: CIVector(x: 0, y: 0)])
            .cropped(to: ci.extent)
        return CIContext(options: [.useSoftwareRenderer: false]).createCGImage(out, from: ci.extent)
    }

    // MARK: - 布局与绘制

    private func layoutToolbar() {
        guard case .selected = phase, let sel = selection, case .none = drag else { toolbar.isHidden = true; return }
        let size = toolbar.frame.size
        var x = sel.maxX - size.width
        x = min(max(6, x), bounds.width - size.width - 6)
        var y = sel.minY - size.height - 8
        if y < 6 {
            y = sel.maxY + 8
            if y + size.height > bounds.height - 6 { y = sel.minY + 8 }
        }
        toolbar.setFrameOrigin(CGPoint(x: x.rounded(), y: y.rounded()))
        toolbar.isHidden = false
        toolbar.needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        let isActive = controller.activeView === self

        if let sel = selection, !annotations.isEmpty || current != nil {
            ctx.saveGState()
            ctx.clip(to: sel)
            for a in annotations { a.draw(in: ctx, mosaicSource: pixelated, imageBounds: bounds) }
            current?.draw(in: ctx, mosaicSource: pixelated, imageBounds: bounds)
            ctx.restoreGState()
        }

        // 选区外变暗
        let focus = selection ?? hoverRect
        ctx.saveGState()
        ctx.addRect(bounds)
        if let focus { ctx.addRect(focus) }
        ctx.setFillColor(NSColor(white: 0, alpha: 0.42).cgColor)
        ctx.fillPath(using: .evenOdd)
        ctx.restoreGState()

        if let sel = selection {
            ctx.setStrokeColor(accent.cgColor)
            ctx.setLineWidth(1.5)
            ctx.stroke(sel.insetBy(dx: -0.75, dy: -0.75))
            if case .selected = phase, case .none = drag, tool == nil || annotations.isEmpty {
                for (_, c) in handlePoints(sel) {
                    let r = CGRect(x: c.x - 3.5, y: c.y - 3.5, width: 7, height: 7)
                    ctx.setFillColor(NSColor.white.cgColor)
                    ctx.fill(r)
                    ctx.setStrokeColor(accent.cgColor)
                    ctx.setLineWidth(1)
                    ctx.stroke(r)
                }
            }
            drawSizeLabel(sel)
        } else if let h = hoverRect, isActive || controller.activeView == nil {
            ctx.setStrokeColor(accent.cgColor)
            ctx.setLineWidth(3)
            ctx.stroke(h.insetBy(dx: 1.5, dy: 1.5))
        }

        var showLoupe = false
        switch phase {
        case .idle: showLoupe = controller.activeView == nil || isActive
        case .creating: showLoupe = true
        case .selected:
            if case .resize = drag { showLoupe = true }
        }
        if showLoupe, bounds.contains(mouse) { drawLoupe(ctx) }
    }

    private func drawSizeLabel(_ sel: CGRect) {
        let text = "\(Int((sel.width * scale).rounded())) × \(Int((sel.height * scale).rounded()))"
        let attrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.monospacedDigitSystemFont(ofSize: 11.5, weight: .medium),
            .foregroundColor: NSColor.white,
        ]
        let s = (text as NSString).size(withAttributes: attrs)
        let box = CGSize(width: s.width + 12, height: s.height + 6)
        var y = sel.maxY + 5
        if y + box.height > bounds.height { y = sel.maxY - box.height - 5 }
        let rect = CGRect(x: max(2, sel.minX), y: y, width: box.width, height: box.height)
        NSColor(white: 0.08, alpha: 0.85).setFill()
        NSBezierPath(roundedRect: rect, xRadius: 4, yRadius: 4).fill()
        (text as NSString).draw(at: CGPoint(x: rect.minX + 6, y: rect.minY + 3), withAttributes: attrs)
    }

    private struct PixelColor { var r, g, b: Int; var hex: String { String(format: "#%02X%02X%02X", r, g, b) } }

    private func pixelColor(at p: CGPoint) -> PixelColor? {
        let px = Int(p.x * scale), py = Int((bounds.height - p.y) * scale)
        guard px >= 0, py >= 0, px < image.width, py < image.height,
              let one = image.cropping(to: CGRect(x: px, y: py, width: 1, height: 1)) else { return nil }
        var buf = [UInt8](repeating: 0, count: 4)
        guard let ctx = CGContext(data: &buf, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
        ctx.draw(one, in: CGRect(x: 0, y: 0, width: 1, height: 1))
        return PixelColor(r: Int(buf[0]), g: Int(buf[1]), b: Int(buf[2]))
    }

    /// 放大镜：显示光标附近像素、坐标和颜色
    private func drawLoupe(_ ctx: CGContext) {
        let n = 21, cell: CGFloat = 6
        let size = CGFloat(n) * cell
        let px = Int(mouse.x * scale), py = Int((bounds.height - mouse.y) * scale)
        let half = n / 2
        let infoH: CGFloat = 40

        var origin = CGPoint(x: mouse.x + 22, y: mouse.y - 22 - size - infoH)
        if origin.x + size > bounds.width - 4 { origin.x = mouse.x - 22 - size }
        if origin.y < 4 { origin.y = mouse.y + 22 }
        let loupe = CGRect(x: origin.x, y: origin.y + infoH, width: size, height: size)
        let info = CGRect(x: origin.x, y: origin.y, width: size, height: infoH)

        ctx.saveGState()
        ctx.setShadow(offset: CGSize(width: 0, height: -2), blur: 8, color: NSColor(white: 0, alpha: 0.5).cgColor)
        ctx.setFillColor(NSColor(white: 0.1, alpha: 1).cgColor)
        ctx.fill(loupe.union(info))
        ctx.restoreGState()

        let want = CGRect(x: px - half, y: py - half, width: n, height: n)
        let imgRect = CGRect(x: 0, y: 0, width: image.width, height: image.height)
        let got = want.intersection(imgRect)
        if !got.isNull, let crop = image.cropping(to: got) {
            let dst = CGRect(x: loupe.minX + (got.minX - want.minX) * cell,
                             y: loupe.maxY - (got.maxY - want.minY) * cell,
                             width: got.width * cell, height: got.height * cell)
            ctx.saveGState()
            ctx.interpolationQuality = .none
            ctx.clip(to: loupe)
            ctx.draw(crop, in: dst)
            ctx.restoreGState()
        }
        // 中心十字
        ctx.setFillColor(accent.withAlphaComponent(0.35).cgColor)
        ctx.fill(CGRect(x: loupe.minX, y: loupe.midY - cell / 2, width: size, height: cell))
        ctx.fill(CGRect(x: loupe.midX - cell / 2, y: loupe.minY, width: cell, height: size))
        ctx.setStrokeColor(NSColor.white.cgColor)
        ctx.setLineWidth(1)
        ctx.stroke(CGRect(x: loupe.midX - cell / 2, y: loupe.midY - cell / 2, width: cell, height: cell))
        ctx.setStrokeColor(NSColor(white: 1, alpha: 0.8).cgColor)
        ctx.stroke(loupe.union(info).insetBy(dx: 0.5, dy: 0.5))

        let attrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.monospacedDigitSystemFont(ofSize: 10.5, weight: .regular),
            .foregroundColor: NSColor(white: 0.92, alpha: 1),
        ]
        ("\(px), \(py)" as NSString).draw(at: CGPoint(x: info.minX + 8, y: info.minY + 22), withAttributes: attrs)
        if let c = pixelColor(at: mouse) {
            let sw = CGRect(x: info.minX + 8, y: info.minY + 7, width: 10, height: 10)
            ctx.setFillColor(CGColor(srgbRed: CGFloat(c.r) / 255, green: CGFloat(c.g) / 255, blue: CGFloat(c.b) / 255, alpha: 1))
            ctx.fill(sw)
            ctx.setStrokeColor(NSColor(white: 1, alpha: 0.6).cgColor)
            ctx.stroke(sw)
            ("\(c.hex)  按 C 复制" as NSString).draw(at: CGPoint(x: info.minX + 24, y: info.minY + 6), withAttributes: attrs)
        }
    }
}
