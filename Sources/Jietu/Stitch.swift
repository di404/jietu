import AppKit

// MARK: - 台词拼接

/// 字幕区，用占图片高度的比例表示（0 在顶部）
struct SubtitleBand: Equatable {
    var top: CGFloat
    var bottom: CGFloat

    static let minHeight: CGFloat = 0.02
    static let fallback = SubtitleBand(top: 0.83, bottom: 0.97)
    private static let key = "subtitleBand"

    var height: CGFloat { bottom - top }

    func clamped() -> SubtitleBand {
        var b = self
        b.top = min(max(0, b.top), 1 - Self.minHeight)
        b.bottom = min(max(b.top + Self.minHeight, b.bottom), 1)
        return b
    }

    /// 用户调整过的字幕区；没调过时为 nil
    static var saved: SubtitleBand? {
        get {
            guard let a = UserDefaults.standard.array(forKey: key) as? [Double], a.count == 2 else { return nil }
            return SubtitleBand(top: a[0], bottom: a[1]).clamped()
        }
        set {
            if let newValue { UserDefaults.standard.set([Double(newValue.top), Double(newValue.bottom)], forKey: key) }
            else { UserDefaults.standard.removeObject(forKey: key) }
        }
    }
}

enum Stitch {
    /// 一段在长图里占的位置：从原图裁下 src（像素，左上原点），按输出宽度缩放
    struct Segment {
        var index: Int
        var src: CGRect
        var height: CGFloat   // 在输出里的高度（以输出宽度为 1 计算前的像素）
    }

    /// 第一张保留从顶部到字幕区底边，之后每张只保留字幕区。所有图都缩放到第一张的宽度。
    static func segments(_ frames: [CGImage], band: SubtitleBand, width: CGFloat) -> [Segment] {
        frames.enumerated().map { i, f in
            let h = CGFloat(f.height)
            let top = i == 0 ? 0 : (band.top * h).rounded()
            let bottom = max(top + 1, (band.bottom * h).rounded())
            let src = CGRect(x: 0, y: top, width: CGFloat(f.width), height: bottom - top)
            return Segment(index: i, src: src, height: max(1, (src.height * width / CGFloat(f.width)).rounded()))
        }
    }

    static func compose(_ frames: [CGImage], band: SubtitleBand) -> CGImage? {
        guard let first = frames.first else { return nil }
        let width = CGFloat(first.width)
        let segs = segments(frames, band: band, width: width)
        let total = segs.reduce(0) { $0 + $1.height }
        guard let ctx = CGContext(data: nil, width: Int(width), height: Int(total), bitsPerComponent: 8, bytesPerRow: 0,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
        ctx.interpolationQuality = .high
        // CGContext 以左下为原点，从上往下排时要倒着算 y
        var y = total
        for s in segs {
            y -= s.height
            guard let piece = frames[s.index].cropping(to: s.src) else { continue }
            ctx.draw(piece, in: CGRect(x: 0, y: y, width: width, height: s.height))
        }
        return ctx.makeImage()
    }

    /// 找字幕所在的横条：在画面下半部分找“亮且边缘锐利”的像素最集中的几行。
    static func detectBand(_ frames: [CGImage]) -> SubtitleBand? {
        guard !frames.isEmpty else { return nil }
        let bins = 200, searchFrom = 0.45
        var score = [Double](repeating: 0, count: bins)
        var used = 0
        let step = max(1, frames.count / 8)
        for f in stride(from: 0, to: frames.count, by: step).prefix(8).map({ frames[$0] }) {
            let w = min(640, f.width), h = max(1, Int((Double(f.height) * Double(w) / Double(f.width)).rounded()))
            var px = [UInt8](repeating: 0, count: w * h)
            guard let ctx = CGContext(data: &px, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w,
                                      space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue) else { continue }
            ctx.interpolationQuality = .medium
            ctx.draw(f, in: CGRect(x: 0, y: 0, width: w, height: h))
            // 灰度缓冲区第 0 行是图片顶部
            var rowScore = [Double](repeating: 0, count: h)
            for r in Int(Double(h) * searchFrom)..<h {
                var hits = 0
                let base = r * w
                for c in 2..<(w - 2) {
                    let v = Int(px[base + c])
                    guard v >= 175 else { continue }
                    if v - Int(px[base + c - 2]) > 70 || v - Int(px[base + c + 2]) > 70 { hits += 1 }
                }
                rowScore[r] = Double(hits) / Double(w)
            }
            for b in 0..<bins {
                let r = min(h - 1, Int(Double(b) / Double(bins) * Double(h)))
                score[b] += rowScore[r]
            }
            used += 1
        }
        guard used > 0 else { return nil }
        let avg = score.map { $0 / Double(used) }
        let smooth = (0..<bins).map { i -> Double in
            let lo = max(0, i - 2), hi = min(bins - 1, i + 2)
            return avg[lo...hi].reduce(0, +) / Double(hi - lo + 1)
        }
        guard let peakIndex = smooth.indices.max(by: { smooth[$0] < smooth[$1] }) else { return nil }
        let peak = smooth[peakIndex]
        guard peak >= 0.012 else { return nil }
        let floor = peak * 0.3, maxGap = 5
        func grow(_ dir: Int) -> Int {
            var edge = peakIndex, i = peakIndex + dir, gap = 0
            while i >= 0, i < bins {
                if smooth[i] >= floor { edge = i; gap = 0 } else { gap += 1; if gap > maxGap { break } }
                i += dir
            }
            return edge
        }
        let top = Double(grow(-1)) / Double(bins), bottom = Double(grow(1) + 1) / Double(bins)
        let pad = max(0.012, (bottom - top) * 0.3)
        let band = SubtitleBand(top: top - pad, bottom: bottom + pad).clamped()
        return band.height > 0.35 ? nil : band
    }
}

// MARK: - 连续截图结束后的保存窗口

final class FinishWindow: NSWindow, NSWindowDelegate {
    private static var open: [FinishWindow] = []

    private var frames: [CGImage]
    private var removed: [(Int, CGImage)] = []
    private let preview: StitchPreviewView
    private let scroll = NSScrollView()
    private let separateButton = NSButton(title: "", target: nil, action: nil)
    private var done = false

    static func show(_ frames: [CGImage], on screen: NSScreen) {
        let w = FinishWindow(frames: frames, screen: screen)
        open.append(w)
        NSApp.activate(ignoringOtherApps: true)
        w.makeKeyAndOrderFront(nil)
    }

    private init(frames: [CGImage], screen: NSScreen) {
        self.frames = frames
        let band = SubtitleBand.saved ?? Stitch.detectBand(frames) ?? .fallback
        preview = StitchPreviewView(frames: frames, band: band, scale: screen.backingScaleFactor)

        // 预览宽度：原图的点尺寸，但不超过屏幕能放下的范围
        let vf = screen.visibleFrame
        let first = frames[0]
        let nativeWidth = CGFloat(first.width) / screen.backingScaleFactor
        let previewWidth = min(max(nativeWidth, 360), 760)
        let barHeight: CGFloat = 60
        let contentHeight = min(preview.height(forWidth: previewWidth) + 32, vf.height * 0.8 - barHeight)
        let size = CGSize(width: previewWidth + 32, height: contentHeight + barHeight)

        super.init(contentRect: CGRect(x: vf.midX - size.width / 2, y: vf.midY - size.height / 2 + 30, width: size.width, height: size.height),
                   styleMask: [.titled, .closable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
        title = "连续截图"
        isReleasedWhenClosed = false
        delegate = self
        minSize = CGSize(width: 420, height: 320)
        appearance = NSAppearance(named: .darkAqua)
        backgroundColor = NSColor(white: 0.12, alpha: 1)

        preview.onChange = { [weak self] in self?.layoutPreview() }
        preview.onRemove = { [weak self] i in self?.remove(at: i) }
        preview.onBandChanged = { SubtitleBand.saved = $0 }

        let doc = FlippedView()
        doc.addSubview(preview)
        scroll.documentView = doc
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        scroll.automaticallyAdjustsContentInsets = true

        let detect = NSButton(title: "自动对准字幕", target: self, action: #selector(autoDetect))
        detect.bezelStyle = .rounded
        separateButton.target = self
        separateButton.action = #selector(saveSeparately)
        separateButton.bezelStyle = .rounded
        let stitch = NSButton(title: "保存长图", target: self, action: #selector(saveStitched))
        stitch.bezelStyle = .rounded
        stitch.keyEquivalent = "\r"
        let spacer = NSView()
        spacer.setContentHuggingPriority(.init(1), for: .horizontal)
        let bar = NSStackView(views: [detect, spacer, separateButton, stitch])
        bar.spacing = 10
        bar.edgeInsets = NSEdgeInsets(top: 0, left: 16, bottom: 0, right: 16)

        let content = NSView()
        for v in [scroll, bar] as [NSView] {
            v.translatesAutoresizingMaskIntoConstraints = false
            content.addSubview(v)
        }
        let line = NSBox()
        line.boxType = .separator
        line.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(line)
        NSLayoutConstraint.activate([
            scroll.topAnchor.constraint(equalTo: content.topAnchor),
            scroll.leadingAnchor.constraint(equalTo: content.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: content.trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: line.topAnchor),
            line.leadingAnchor.constraint(equalTo: content.leadingAnchor),
            line.trailingAnchor.constraint(equalTo: content.trailingAnchor),
            line.bottomAnchor.constraint(equalTo: bar.topAnchor),
            bar.leadingAnchor.constraint(equalTo: content.leadingAnchor),
            bar.trailingAnchor.constraint(equalTo: content.trailingAnchor),
            bar.bottomAnchor.constraint(equalTo: content.bottomAnchor),
            bar.heightAnchor.constraint(equalToConstant: barHeight),
        ])
        contentView = content
        updateCount()
        content.layoutSubtreeIfNeeded()
        layoutPreview()
    }

    private func updateCount() {
        separateButton.title = "分别保存 \(frames.count) 张"
    }

    func windowDidResize(_ notification: Notification) { layoutPreview() }

    private func layoutPreview() {
        guard let doc = scroll.documentView else { return }
        let available = scroll.contentSize.width
        let width = min(available - 32, preview.maxWidth)
        let h = preview.height(forWidth: width)
        preview.frame = CGRect(x: ((available - width) / 2).rounded(), y: 16, width: width, height: h)
        doc.frame = CGRect(x: 0, y: 0, width: available, height: max(h + 32, scroll.contentSize.height))
        preview.needsDisplay = true
    }

    private func remove(at i: Int) {
        guard frames.count > 1 else { return }
        removed.append((i, frames.remove(at: i)))
        preview.frames = frames
        updateCount()
        layoutPreview()
    }

    @objc func undo(_ sender: Any?) {
        guard let (i, img) = removed.popLast() else { return }
        frames.insert(img, at: min(i, frames.count))
        preview.frames = frames
        updateCount()
        layoutPreview()
    }

    override func keyDown(with event: NSEvent) {
        if event.modifierFlags.contains(.command), event.charactersIgnoringModifiers == "z" { undo(nil); return }
        super.keyDown(with: event)
    }

    @objc private func autoDetect() {
        guard let band = Stitch.detectBand(frames) else { Toast.show("没有找到字幕"); return }
        preview.band = band
        SubtitleBand.saved = band
        layoutPreview()
    }

    @objc private func saveSeparately() {
        let folder = Prefs.saveFolder.appendingPathComponent("连续截图 \(Output.stampFormatter.string(from: Date()))", isDirectory: true)
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        for (i, img) in frames.enumerated() {
            Output.write(img, to: folder.appendingPathComponent(String(format: "%03d.png", i + 1)))
        }
        Toast.show("已保存 \(frames.count) 张截图")
        finish()
    }

    @objc private func saveStitched() {
        guard let img = Stitch.compose(frames, band: preview.band) else { Toast.show("拼接失败"); return }
        let folder = Prefs.saveFolder
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        Output.write(img, to: folder.appendingPathComponent("台词长图 \(Output.stampFormatter.string(from: Date())).png"))
        Output.copy(img)
        Toast.show("长图已保存并复制")
        finish()
    }

    private func finish() {
        done = true
        close()
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        if done { return true }
        let alert = NSAlert()
        alert.messageText = "放弃这 \(frames.count) 张截图吗？"
        alert.informativeText = "关闭后这些截图不会保存。"
        alert.addButton(withTitle: "取消")
        alert.addButton(withTitle: "放弃")
        alert.buttons[1].hasDestructiveAction = true
        alert.beginSheetModal(for: self) { [weak self] resp in
            if resp == .alertSecondButtonReturn { self?.finish() }
        }
        return false
    }

    func windowWillClose(_ notification: Notification) {
        FinishWindow.open.removeAll { $0 === self }
    }
}

private final class FlippedView: NSView {
    override var isFlipped: Bool { true }
}

/// 按真实拼接结果画出来：第一张完整显示（字幕区以下会被裁掉，画暗），之后每张只显示字幕区。
/// 在第一张上拖动字幕框的上下边或整个框来调整。
final class StitchPreviewView: NSView {
    var frames: [CGImage] { didSet { hover = nil } }
    var band: SubtitleBand
    var onChange: () -> Void = {}
    var onRemove: (Int) -> Void = { _ in }
    var onBandChanged: (SubtitleBand) -> Void = { _ in }
    let maxWidth: CGFloat

    private enum Drag { case top, bottom, move }
    private var drag: (Drag, CGFloat, SubtitleBand)?
    private var hover: Int?
    private var hoverRemove = false

    init(frames: [CGImage], band: SubtitleBand, scale: CGFloat) {
        self.frames = frames
        self.band = band
        self.maxWidth = CGFloat(frames[0].width) / scale
        super.init(frame: .zero)
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect], owner: self))
    }

    required init?(coder: NSCoder) { fatalError() }

    override var isFlipped: Bool { true }

    /// 每张图在视图里的位置。第一张给出整张图的高度。
    private func layout(width: CGFloat) -> [(index: Int, rect: CGRect, src: CGRect)] {
        var y: CGFloat = 0
        return frames.enumerated().map { i, f in
            let s = width / CGFloat(f.width)
            let fh = CGFloat(f.height)
            let src = i == 0 ? CGRect(x: 0, y: 0, width: CGFloat(f.width), height: fh)
                : CGRect(x: 0, y: (band.top * fh).rounded(), width: CGFloat(f.width), height: max(1, (band.height * fh).rounded()))
            let r = CGRect(x: 0, y: y, width: width, height: src.height * s)
            y += r.height
            return (i, r, src)
        }
    }

    func height(forWidth width: CGFloat) -> CGFloat {
        layout(width: width).last?.rect.maxY ?? 0
    }

    private var coverRect: CGRect { layout(width: bounds.width).first?.rect ?? .zero }

    private func bandRect() -> CGRect {
        let c = coverRect
        return CGRect(x: c.minX, y: c.minY + band.top * c.height, width: c.width, height: band.height * c.height)
    }

    private func removeButtonRect(for r: CGRect) -> CGRect {
        let d: CGFloat = 22
        return CGRect(x: r.maxX - d - 6, y: r.midY - d / 2, width: d, height: d)
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        let items = layout(width: bounds.width)
        ctx.interpolationQuality = .high
        for item in items where item.rect.intersects(dirtyRect) {
            guard let piece = frames[item.index].cropping(to: item.src) else { continue }
            // 视图是翻转坐标，画 CGImage 前要再翻回来
            ctx.saveGState()
            ctx.translateBy(x: 0, y: item.rect.maxY)
            ctx.scaleBy(x: 1, y: -1)
            ctx.draw(piece, in: CGRect(x: item.rect.minX, y: 0, width: item.rect.width, height: item.rect.height))
            ctx.restoreGState()
        }

        // 第一张里不会进入长图的部分（字幕区以下）
        let c = coverRect, b = bandRect()
        NSColor(white: 0, alpha: 0.55).setFill()
        CGRect(x: c.minX, y: b.maxY, width: c.width, height: c.maxY - b.maxY).fill()

        // 字幕框
        let frame = NSBezierPath(rect: b.insetBy(dx: 1, dy: 1))
        frame.lineWidth = 2
        accent.setStroke()
        frame.stroke()
        accent.withAlphaComponent(0.08).setFill()
        b.fill()
        for y in [b.minY, b.maxY] {
            let grip = NSBezierPath(roundedRect: CGRect(x: b.midX - 18, y: y - 3, width: 36, height: 6), xRadius: 3, yRadius: 3)
            accent.setFill()
            grip.fill()
            NSColor.white.setStroke()
            grip.lineWidth = 1
            grip.stroke()
        }

        // 每段之间的细线，方便分辨
        NSColor(white: 1, alpha: 0.18).setFill()
        for item in items.dropFirst() { CGRect(x: item.rect.minX, y: item.rect.minY, width: item.rect.width, height: 1).fill() }

        if let h = hover, h > 0, h < items.count {
            let r = items[h].rect
            NSColor(white: 1, alpha: 0.08).setFill()
            r.fill()
            let br = removeButtonRect(for: r)
            NSColor(white: hoverRemove ? 0.28 : 0.08, alpha: 0.9).setFill()
            NSBezierPath(ovalIn: br).fill()
            if let img = symbolImage("xmark", size: 10, color: .white) {
                let s = img.size
                img.draw(in: CGRect(x: br.midX - s.width / 2, y: br.midY - s.height / 2, width: s.width, height: s.height))
            }
        }
    }

    private func hit(_ p: CGPoint) -> Drag? {
        let b = bandRect()
        guard p.x >= b.minX, p.x <= b.maxX else { return nil }
        if abs(p.y - b.minY) <= 6 { return .top }
        if abs(p.y - b.maxY) <= 6 { return .bottom }
        if b.contains(p) { return .move }
        return nil
    }

    override func resetCursorRects() {
        let b = bandRect()
        addCursorRect(CGRect(x: b.minX, y: b.minY - 6, width: b.width, height: 12), cursor: .resizeUpDown)
        addCursorRect(CGRect(x: b.minX, y: b.maxY - 6, width: b.width, height: 12), cursor: .resizeUpDown)
        if b.height > 12 { addCursorRect(b.insetBy(dx: 0, dy: 6), cursor: .openHand) }
    }

    override func mouseMoved(with event: NSEvent) {
        let p = convert(event.locationInWindow, from: nil)
        let items = layout(width: bounds.width)
        let h = items.first { $0.rect.contains(p) }?.index
        let onRemove = h.map { $0 > 0 && removeButtonRect(for: items[$0].rect).contains(p) } ?? false
        if h != hover || onRemove != hoverRemove {
            hover = h
            hoverRemove = onRemove
            needsDisplay = true
        }
    }

    override func mouseExited(with event: NSEvent) {
        hover = nil
        needsDisplay = true
    }

    override func mouseDown(with event: NSEvent) {
        let p = convert(event.locationInWindow, from: nil)
        if let h = hover, h > 0, hoverRemove {
            hover = nil
            onRemove(h)
            return
        }
        if let d = hit(p) {
            drag = (d, p.y, band)
            if d == .move { NSCursor.closedHand.set() }
        }
    }

    override func mouseDragged(with event: NSEvent) {
        guard let (kind, startY, start) = drag else { return }
        let p = convert(event.locationInWindow, from: nil)
        let dy = (p.y - startY) / max(1, coverRect.height)
        var b = start
        switch kind {
        case .top: b.top = min(start.top + dy, start.bottom - SubtitleBand.minHeight)
        case .bottom: b.bottom = max(start.bottom + dy, start.top + SubtitleBand.minHeight)
        case .move:
            let shift = min(max(dy, -start.top), 1 - start.bottom)
            b.top = start.top + shift
            b.bottom = start.bottom + shift
        }
        b = b.clamped()
        guard b != band else { return }
        band = b
        onChange()
        window?.invalidateCursorRects(for: self)
    }

    override func mouseUp(with event: NSEvent) {
        if drag != nil {
            drag = nil
            onBandChanged(band)
            window?.invalidateCursorRects(for: self)
        }
    }
}
