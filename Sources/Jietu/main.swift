import AppKit
import ServiceManagement

final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuDelegate {
    private var statusItem: NSStatusItem!
    private var settings: SettingsWindow?

    func applicationDidFinishLaunching(_ notification: Notification) {
        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        let icon = NSImage(systemSymbolName: "scissors", accessibilityDescription: "截图")
        icon?.isTemplate = true
        statusItem.button?.image = icon

        let menu = NSMenu()
        menu.delegate = self
        add(menu, "区域截图", #selector(regionCapture), .region)
        add(menu, "全屏截图", #selector(fullScreenCapture), .fullScreen)
        add(menu, "连续截图", #selector(toggleContinuous), .continuous)
        menu.addItem(.separator())
        menu.addItem(withTitle: "打开截图文件夹", action: #selector(openFolder), keyEquivalent: "").target = self
        menu.addItem(withTitle: "设置…", action: #selector(openSettings), keyEquivalent: ",").target = self
        menu.addItem(.separator())
        menu.addItem(withTitle: "退出", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        statusItem.menu = menu

        HotKeyBindings.shared.actions = [
            .region: { OverlayController.begin(.edit) },
            .fullScreen: { [weak self] in self?.fullScreenCapture() },
            .continuous: { ContinuousSession.toggle() },
        ]
        HotKeyBindings.shared.reload()
        if !HotKeyBindings.shared.failed.isEmpty {
            let names = HotKeyBindings.shared.failed.map { "\($0.title)（\($0.display)）" }.joined(separator: "、")
            Toast.show("快捷键被占用：\(names)，请在设置里更换")
        }

        NotificationCenter.default.addObserver(forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main) { _ in
            Capture.invalidate()
        }

        if !Capture.hasPermission {
            CGRequestScreenCaptureAccess()
        } else {
            // 预热，让第一次截图更快
            Task { _ = try? await Capture.content() }
        }
    }

    private func add(_ menu: NSMenu, _ title: String, _ action: Selector, _ hotKey: HotKeyAction) {
        let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
        item.target = self
        item.representedObject = hotKey.rawValue
        menu.addItem(item)
    }

    func menuNeedsUpdate(_ menu: NSMenu) {
        for item in menu.items {
            guard let raw = item.representedObject as? String, let a = HotKeyAction(rawValue: raw) else { continue }
            item.keyEquivalent = a.key?.menuKeyEquivalent ?? ""
            item.keyEquivalentModifierMask = a.key?.modifierMask ?? []
        }
        menu.items.first { $0.action == #selector(toggleContinuous) }?.title =
            ContinuousSession.current == nil ? "连续截图" : "结束连续截图"
    }

    @objc func regionCapture() {
        // 等菜单收起后再冻结画面
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { OverlayController.begin(.edit) }
    }

    @objc func toggleContinuous() {
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { ContinuousSession.toggle() }
    }

    @objc func fullScreenCapture() {
        guard Capture.hasPermission else { showPermissionAlert(); return }
        let screen = screenUnderMouse()
        Task { @MainActor in
            do {
                let img = try await Capture.captureScreen(screen)
                Output.copy(img)
                Output.saveToFolder(img)
                Toast.show("全屏截图已保存并复制", on: screen)
            } catch {
                Log.write("全屏截图失败 \(error)")
                Capture.invalidate()
                reportCaptureError(error)
            }
        }
    }

    @objc func openFolder() {
        let f = Prefs.saveFolder
        try? FileManager.default.createDirectory(at: f, withIntermediateDirectories: true)
        NSWorkspace.shared.open(f)
    }

    @objc func openSettings() {
        if settings == nil { settings = SettingsWindow() }
        NSApp.activate(ignoringOtherApps: true)
        settings?.center()
        settings?.makeKeyAndOrderFront(nil)
    }
}

let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.setActivationPolicy(.accessory)
app.run()
