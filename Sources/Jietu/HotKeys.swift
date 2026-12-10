import AppKit
import Carbon.HIToolbox

/// 一个按键组合：Carbon 键码 + Carbon 修饰键
struct HotKey: Equatable {
    var keyCode: UInt32
    var modifiers: UInt32

    init(keyCode: UInt32, modifiers: UInt32) {
        self.keyCode = keyCode
        self.modifiers = modifiers
    }

    init(keyCode: Int, _ flags: NSEvent.ModifierFlags) {
        var m: UInt32 = 0
        if flags.contains(.control) { m |= UInt32(controlKey) }
        if flags.contains(.option) { m |= UInt32(optionKey) }
        if flags.contains(.shift) { m |= UInt32(shiftKey) }
        if flags.contains(.command) { m |= UInt32(cmdKey) }
        self.init(keyCode: UInt32(keyCode), modifiers: m)
    }

    var modifierMask: NSEvent.ModifierFlags {
        var m: NSEvent.ModifierFlags = []
        if modifiers & UInt32(controlKey) != 0 { m.insert(.control) }
        if modifiers & UInt32(optionKey) != 0 { m.insert(.option) }
        if modifiers & UInt32(shiftKey) != 0 { m.insert(.shift) }
        if modifiers & UInt32(cmdKey) != 0 { m.insert(.command) }
        return m
    }

    var display: String {
        var s = ""
        if modifiers & UInt32(controlKey) != 0 { s += "⌃" }
        if modifiers & UInt32(optionKey) != 0 { s += "⌥" }
        if modifiers & UInt32(shiftKey) != 0 { s += "⇧" }
        if modifiers & UInt32(cmdKey) != 0 { s += "⌘" }
        return s + KeyNames.name(for: Int(keyCode))
    }

    /// NSMenuItem 用的按键字符
    var menuKeyEquivalent: String { KeyNames.menuEquivalent(for: Int(keyCode)) }
}

enum KeyNames {
    private static let special: [Int: String] = [
        kVK_Return: "↩", kVK_Tab: "⇥", kVK_Space: "空格", kVK_Delete: "⌫", kVK_ForwardDelete: "⌦",
        kVK_Escape: "⎋", kVK_LeftArrow: "←", kVK_RightArrow: "→", kVK_UpArrow: "↑", kVK_DownArrow: "↓",
        kVK_Home: "↖", kVK_End: "↘", kVK_PageUp: "⇞", kVK_PageDown: "⇟",
        kVK_F1: "F1", kVK_F2: "F2", kVK_F3: "F3", kVK_F4: "F4", kVK_F5: "F5", kVK_F6: "F6",
        kVK_F7: "F7", kVK_F8: "F8", kVK_F9: "F9", kVK_F10: "F10", kVK_F11: "F11", kVK_F12: "F12",
        kVK_F13: "F13", kVK_F14: "F14", kVK_F15: "F15", kVK_F16: "F16", kVK_F17: "F17", kVK_F18: "F18",
        kVK_F19: "F19", kVK_F20: "F20",
    ]

    private static let functionKeys: [Int: Int] = [
        kVK_F1: NSF1FunctionKey, kVK_F2: NSF2FunctionKey, kVK_F3: NSF3FunctionKey, kVK_F4: NSF4FunctionKey,
        kVK_F5: NSF5FunctionKey, kVK_F6: NSF6FunctionKey, kVK_F7: NSF7FunctionKey, kVK_F8: NSF8FunctionKey,
        kVK_F9: NSF9FunctionKey, kVK_F10: NSF10FunctionKey, kVK_F11: NSF11FunctionKey, kVK_F12: NSF12FunctionKey,
    ]

    static func isFunctionKey(_ code: Int) -> Bool {
        (special[code] ?? "").hasPrefix("F")
    }

    static func name(for code: Int) -> String {
        if let s = special[code] { return s }
        return character(for: code)?.uppercased() ?? "#\(code)"
    }

    static func menuEquivalent(for code: Int) -> String {
        if let f = functionKeys[code], let u = UnicodeScalar(f) { return String(Character(u)) }
        if special[code] != nil { return "" }
        return character(for: code)?.lowercased() ?? ""
    }

    /// 用当前键盘布局把键码翻译成字符
    private static func character(for code: Int) -> String? {
        guard let source = TISCopyCurrentASCIICapableKeyboardLayoutInputSource()?.takeRetainedValue(),
              let ptr = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) else { return nil }
        let data = Unmanaged<CFData>.fromOpaque(ptr).takeUnretainedValue() as Data
        return data.withUnsafeBytes { raw -> String? in
            guard let layout = raw.baseAddress?.assumingMemoryBound(to: UCKeyboardLayout.self) else { return nil }
            var dead: UInt32 = 0
            var chars = [UniChar](repeating: 0, count: 4)
            var len = 0
            let status = UCKeyTranslate(layout, UInt16(code), UInt16(kUCKeyActionDisplay), 0, UInt32(LMGetKbdType()),
                                        OptionBits(kUCKeyTranslateNoDeadKeysBit), &dead, chars.count, &len, &chars)
            guard status == noErr, len > 0 else { return nil }
            return String(utf16CodeUnits: chars, count: len)
        }
    }
}

/// 可配置的快捷键动作
enum HotKeyAction: String, CaseIterable {
    case region, fullScreen, continuous, shoot

    var title: String {
        switch self {
        case .region: return "区域截图"
        case .fullScreen: return "全屏截图"
        case .continuous: return "开始或结束连续截图"
        case .shoot: return "连续截图时截一张"
        }
    }

    /// 默认用 ⌃⌥ 加数字，很少和其他软件冲突
    var defaultKey: HotKey {
        let m = UInt32(controlKey | optionKey)
        switch self {
        case .region: return HotKey(keyCode: UInt32(kVK_ANSI_1), modifiers: m)
        case .fullScreen: return HotKey(keyCode: UInt32(kVK_ANSI_2), modifiers: m)
        case .continuous: return HotKey(keyCode: UInt32(kVK_ANSI_3), modifiers: m)
        case .shoot: return HotKey(keyCode: UInt32(kVK_ANSI_4), modifiers: m)
        }
    }

    private var defaultsKey: String { "hotkey.v2." + rawValue }

    /// nil 表示用户清除了这个快捷键
    var key: HotKey? {
        get {
            guard let arr = UserDefaults.standard.array(forKey: defaultsKey) as? [Int], arr.count == 2 else { return defaultKey }
            return arr[0] < 0 ? nil : HotKey(keyCode: UInt32(arr[0]), modifiers: UInt32(arr[1]))
        }
        nonmutating set {
            let arr = newValue.map { [Int($0.keyCode), Int($0.modifiers)] } ?? [-1, 0]
            UserDefaults.standard.set(arr, forKey: defaultsKey)
        }
    }

    var display: String { key?.display ?? "未设置" }
}

/// 基于 Carbon RegisterEventHotKey 的全局快捷键，不需要辅助功能权限。
final class HotKeyCenter {
    static let shared = HotKeyCenter()

    private var handlers: [UInt32: () -> Void] = [:]
    private var refs: [UInt32: EventHotKeyRef] = [:]
    private var nextID: UInt32 = 1

    private init() {
        var spec = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        let status = InstallEventHandler(GetApplicationEventTarget(), { _, event, _ -> OSStatus in
            var hk = EventHotKeyID()
            let status = GetEventParameter(event, EventParamName(kEventParamDirectObject),
                                           EventParamType(typeEventHotKeyID), nil,
                                           MemoryLayout<EventHotKeyID>.size, nil, &hk)
            if status == noErr {
                let id = hk.id
                DispatchQueue.main.async { HotKeyCenter.shared.fire(id) }
            }
            return noErr
        }, 1, &spec, nil, nil)
        Log.write("安装快捷键事件处理: \(status)")
    }

    private func fire(_ id: UInt32) {
        Log.write("快捷键触发 id=\(id)")
        handlers[id]?()
    }

    /// 返回注册得到的 id；失败返回 nil（通常是被其他程序占用）
    func register(_ key: HotKey, handler: @escaping () -> Void) -> UInt32? {
        let id = nextID
        nextID += 1
        var ref: EventHotKeyRef?
        let hkID = EventHotKeyID(signature: OSType(0x4A54_5343), id: id) // 'JTSC'
        let status = RegisterEventHotKey(key.keyCode, key.modifiers, hkID, GetApplicationEventTarget(), 0, &ref)
        Log.write("注册快捷键 \(key.display) id=\(id) 结果=\(status)")
        guard status == noErr, let ref else { return nil }
        refs[id] = ref
        handlers[id] = handler
        return id
    }

    func unregister(_ id: UInt32?) {
        guard let id, let ref = refs[id] else { return }
        UnregisterEventHotKey(ref)
        refs[id] = nil
        handlers[id] = nil
    }
}

/// 管理常驻快捷键（区域、全屏、连续开关）；“截一张”只在连续截图期间注册
final class HotKeyBindings {
    static let shared = HotKeyBindings()
    private var ids: [HotKeyAction: UInt32] = [:]
    private(set) var failed: Set<HotKeyAction> = []
    private var suspended = false

    var actions: [HotKeyAction: () -> Void] = [:]

    func reload() {
        for id in ids.values { HotKeyCenter.shared.unregister(id) }
        ids.removeAll()
        failed.removeAll()
        guard !suspended else { return }
        for action in [HotKeyAction.region, .fullScreen, .continuous] {
            guard let key = action.key, let handler = actions[action] else { continue }
            if let id = HotKeyCenter.shared.register(key, handler: handler) { ids[action] = id } else { failed.insert(action) }
        }
        ContinuousSession.current?.reloadShootKey()
        NotificationCenter.default.post(name: .hotKeysChanged, object: nil)
    }

    /// 录制快捷键时暂停，避免按下的组合直接触发截图
    func suspend(_ on: Bool) {
        suspended = on
        reload()
    }
}

extension Notification.Name {
    static let hotKeysChanged = Notification.Name("JietuHotKeysChanged")
}

enum Log {
    private static let url = FileManager.default.urls(for: .libraryDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("Logs/Jietu.log")
    private static let queue = DispatchQueue(label: "jietu.log")
    private static let fmt: DateFormatter = { let f = DateFormatter(); f.dateFormat = "MM-dd HH:mm:ss.SSS"; return f }()

    static func write(_ s: String) {
        let line = "\(fmt.string(from: Date())) \(s)\n"
        queue.async {
            if let h = try? FileHandle(forWritingTo: url) {
                h.seekToEndOfFile()
                h.write(line.data(using: .utf8)!)
                try? h.close()
            } else {
                try? line.data(using: .utf8)!.write(to: url)
            }
        }
    }
}
