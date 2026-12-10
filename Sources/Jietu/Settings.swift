import AppKit
import ServiceManagement

final class SettingsWindow: NSWindow {
    private let pathLabel = NSTextField(labelWithString: "")
    private let loginBox = NSButton(checkboxWithTitle: "登录时自动打开", target: nil, action: nil)
    private let messageLabel = NSTextField(wrappingLabelWithString: "")

    init() {
        super.init(contentRect: CGRect(x: 0, y: 0, width: 440, height: 10), styleMask: [.titled, .closable], backing: .buffered, defer: false)
        title = "截图设置"
        isReleasedWhenClosed = false

        pathLabel.lineBreakMode = .byTruncatingMiddle
        pathLabel.textColor = .secondaryLabelColor
        pathLabel.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        refreshPath()
        let change = NSButton(title: "更改…", target: self, action: #selector(changeFolder))
        let folderRow = NSStackView(views: [pathLabel, change])
        folderRow.spacing = 8

        loginBox.target = self
        loginBox.action = #selector(toggleLogin)
        loginBox.state = SMAppService.mainApp.status == .enabled ? .on : .off

        let grid = NSGridView(views: [
            [label("保存位置"), folderRow],
            [label("启动"), loginBox],
            [label("快捷键"), shortcutList()],
        ])
        grid.rowSpacing = 14
        grid.columnSpacing = 14
        grid.column(at: 0).xPlacement = .trailing
        grid.rowAlignment = .firstBaseline
        grid.row(at: 2).rowAlignment = .none
        grid.cell(atColumnIndex: 0, rowIndex: 2).yPlacement = .top
        grid.translatesAutoresizingMaskIntoConstraints = false

        let content = NSView()
        content.addSubview(grid)
        NSLayoutConstraint.activate([
            grid.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 24),
            grid.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -24),
            grid.topAnchor.constraint(equalTo: content.topAnchor, constant: 22),
            grid.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -22),
            content.widthAnchor.constraint(equalToConstant: 440),
        ])
        contentView = content
    }

    private func label(_ s: String) -> NSTextField {
        let l = NSTextField(labelWithString: s)
        l.textColor = .secondaryLabelColor
        return l
    }

    private func shortcutList() -> NSView {
        let rows: [[NSView]] = HotKeyAction.allCases.map { action in
            let r = ShortcutRecorder(action: action)
            r.onMessage = { [weak self] msg in self?.showMessage(msg) }
            return [NSTextField(labelWithString: action.title), r]
        }
        let grid = NSGridView(views: rows)
        grid.rowSpacing = 8
        grid.columnSpacing = 16
        grid.rowAlignment = .none
        for i in 0..<grid.numberOfRows { grid.row(at: i).yPlacement = .center }

        messageLabel.textColor = .systemRed
        messageLabel.font = .systemFont(ofSize: 12)
        messageLabel.isHidden = true
        messageLabel.preferredMaxLayoutWidth = 280
        messageLabel.maximumNumberOfLines = 2

        let reset = NSButton(title: "恢复默认快捷键", target: self, action: #selector(resetShortcuts))
        reset.controlSize = .small
        reset.font = .systemFont(ofSize: NSFont.smallSystemFontSize)

        let stack = NSStackView(views: [grid, messageLabel, reset])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 10
        return stack
    }

    private func showMessage(_ msg: String?) {
        messageLabel.stringValue = msg ?? ""
        messageLabel.isHidden = msg == nil
    }

    @objc private func resetShortcuts() {
        for a in HotKeyAction.allCases { a.key = a.defaultKey }
        HotKeyBindings.shared.reload()
        let failed = HotKeyBindings.shared.failed
        showMessage(failed.isEmpty ? nil : "以下快捷键被其他程序占用：" + failed.map(\.display).joined(separator: "、"))
    }

    private func refreshPath() {
        pathLabel.stringValue = (Prefs.saveFolder.path as NSString).abbreviatingWithTildeInPath
        pathLabel.toolTip = Prefs.saveFolder.path
    }

    @objc private func changeFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.directoryURL = Prefs.saveFolder
        panel.beginSheetModal(for: self) { [weak self] resp in
            guard resp == .OK, let url = panel.url else { return }
            Prefs.saveFolder = url
            self?.refreshPath()
        }
    }

    @objc private func toggleLogin() {
        do {
            if loginBox.state == .on { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
        } catch {
            loginBox.state = SMAppService.mainApp.status == .enabled ? .on : .off
            let a = NSAlert(error: error)
            a.beginSheetModal(for: self)
        }
    }
}

