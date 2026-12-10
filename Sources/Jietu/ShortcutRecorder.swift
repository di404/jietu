import AppKit
import Carbon.HIToolbox

/// 设置窗口里的快捷键录入框：点击后按下新组合即可
final class ShortcutRecorder: NSView {
    let action: HotKeyAction
    var onMessage: (String?) -> Void = { _ in }

    private var recording = false
    private var liveModifiers: NSEvent.ModifierFlags = []
    private var monitor: Any?
    private var resignObserver: Any?
    private var hovering = false

    init(action: HotKeyAction) {
        self.action = action
        super.init(frame: CGRect(x: 0, y: 0, width: 150, height: 26))
        translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            widthAnchor.constraint(equalToConstant: 150),
            heightAnchor.constraint(equalToConstant: 26),
        ])
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect], owner: self))
        NotificationCenter.default.addObserver(forName: .hotKeysChanged, object: nil, queue: .main) { [weak self] _ in
            self?.needsDisplay = true
        }
    }

    required init?(coder: NSCoder) { fatalError() }

    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    private var clearRect: CGRect { CGRect(x: bounds.maxX - 24, y: 0, width: 24, height: bounds.height) }

    override func mouseEntered(with event: NSEvent) { hovering = true; needsDisplay = true }
    override func mouseExited(with event: NSEvent) { hovering = false; needsDisplay = true }

    override func mouseDown(with event: NSEvent) {
        let p = convert(event.locationInWindow, from: nil)
        if recording {
            stop()
        } else if action.key != nil, clearRect.contains(p) {
            action.key = nil
            HotKeyBindings.shared.reload()
            onMessage(nil)
        } else {
            start()
        }
    }

    private func start() {
        recording = true
        liveModifiers = []
        onMessage(nil)
        HotKeyBindings.shared.suspend(true)
        window?.makeFirstResponder(self)
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .flagsChanged]) { [weak self] e in
            guard let self, self.recording else { return e }
            if e.type == .flagsChanged {
                self.liveModifiers = e.modifierFlags.intersection([.control, .option, .shift, .command])
                self.needsDisplay = true
                return e
            }
            self.handle(e)
            return nil
        }
        resignObserver = NotificationCenter.default.addObserver(forName: NSWindow.didResignKeyNotification, object: window, queue: .main) { [weak self] _ in
            self?.stop()
        }
        needsDisplay = true
    }

    private func handle(_ e: NSEvent) {
        let mods = e.modifierFlags.intersection([.control, .option, .shift, .command])
        let code = Int(e.keyCode)
        if mods.isEmpty && code == kVK_Escape { stop(); return }
        if mods.isEmpty && (code == kVK_Delete || code == kVK_ForwardDelete) {
            action.key = nil
            stop()
            return
        }
        guard !mods.intersection([.control, .option, .command]).isEmpty || KeyNames.isFunctionKey(code) else {
            NSSound.beep()
            onMessage("快捷键需要包含 ⌃、⌥ 或 ⌘ 中的至少一个（F1–F20 可以单独使用）。")
            return
        }
        let key = HotKey(keyCode: code, mods)
        if let other = HotKeyAction.allCases.first(where: { $0 != action && $0.key == key }) {
            NSSound.beep()
            onMessage("\(key.display) 已经用于“\(other.title)”。")
            return
        }
        action.key = key
        stop()
    }

    private func stop() {
        guard recording else { return }
        recording = false
        if let monitor { NSEvent.removeMonitor(monitor) }
        if let resignObserver { NotificationCenter.default.removeObserver(resignObserver) }
        monitor = nil
        resignObserver = nil
        HotKeyBindings.shared.suspend(false)
        if let key = action.key, !Self.isAvailable(action: action, key: key) {
            onMessage("\(key.display) 被其他程序占用了，请换一个组合。")
        }
        needsDisplay = true
    }

    /// 检查组合能否注册成功
    private static func isAvailable(action: HotKeyAction, key: HotKey) -> Bool {
        if action == .shoot {
            if ContinuousSession.current != nil { return true }
            guard let id = HotKeyCenter.shared.register(key, handler: {}) else { return false }
            HotKeyCenter.shared.unregister(id)
            return true
        }
        return !HotKeyBindings.shared.failed.contains(action)
    }

    override func draw(_ dirtyRect: NSRect) {
        let r = bounds.insetBy(dx: 0.5, dy: 0.5)
        let path = NSBezierPath(roundedRect: r, xRadius: 6, yRadius: 6)
        (recording ? NSColor.controlAccentColor.withAlphaComponent(0.12) : NSColor.controlBackgroundColor).setFill()
        path.fill()
        (recording ? NSColor.controlAccentColor : NSColor.separatorColor).setStroke()
        path.lineWidth = recording ? 1.5 : 1
        path.stroke()

        let text: String
        var color = NSColor.labelColor
        if recording {
            let m = HotKey(keyCode: 0, liveModifiers).display.dropLast()
            text = m.isEmpty ? "请按下快捷键" : String(m) + "…"
            color = .controlAccentColor
        } else if let key = action.key {
            text = key.display
        } else {
            text = "点击设置"
            color = .tertiaryLabelColor
        }
        let attrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: 13, weight: action.key != nil && !recording ? .medium : .regular),
            .foregroundColor: color,
        ]
        let s = (text as NSString).size(withAttributes: attrs)
        (text as NSString).draw(at: CGPoint(x: (bounds.width - s.width) / 2, y: (bounds.height - s.height) / 2), withAttributes: attrs)

        if !recording, action.key != nil, hovering,
           let img = symbolImage("xmark.circle.fill", size: 12, color: .tertiaryLabelColor) {
            let c = clearRect
            img.draw(in: CGRect(x: c.midX - img.size.width / 2, y: c.midY - img.size.height / 2, width: img.size.width, height: img.size.height))
        }
    }
}
