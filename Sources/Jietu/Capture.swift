import AppKit
import ScreenCaptureKit
import UniformTypeIdentifiers

enum CaptureError: Error { case noDisplay, noPermission }

enum Capture {
    private static var cached: SCShareableContent?

    static func invalidate() { cached = nil }

    static func content(refresh: Bool = false) async throws -> SCShareableContent {
        if !refresh, let cached { return cached }
        let c = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        cached = c
        return c
    }

    static func displayID(of screen: NSScreen) -> CGDirectDisplayID {
        (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value ?? CGMainDisplayID()
    }

    static func display(for screen: NSScreen, in content: SCShareableContent) -> SCDisplay? {
        let id = displayID(of: screen)
        return content.displays.first { $0.displayID == id }
    }

    /// 截取整块屏幕，返回原始像素分辨率的图像
    static func captureScreen(_ screen: NSScreen) async throws -> CGImage {
        let content = try await content()
        guard let display = display(for: screen, in: content) else { throw CaptureError.noDisplay }
        let filter = SCContentFilter(display: display, excludingWindows: [])
        return try await capture(filter: filter, rect: nil, on: screen)
    }

    /// rect 为全局 AppKit 坐标（左下原点）。为 nil 时截整屏。
    static func capture(filter: SCContentFilter, rect: CGRect?, on screen: NSScreen) async throws -> CGImage {
        let scale = screen.backingScaleFactor
        let config = SCStreamConfiguration()
        config.showsCursor = false
        config.captureResolution = .best
        config.colorSpaceName = CGColorSpace.sRGB
        if let rect {
            let local = CGRect(x: rect.minX - screen.frame.minX,
                               y: screen.frame.maxY - rect.maxY,
                               width: rect.width, height: rect.height)
            config.sourceRect = local
            config.width = Int((rect.width * scale).rounded())
            config.height = Int((rect.height * scale).rounded())
        } else {
            config.width = Int((screen.frame.width * scale).rounded())
            config.height = Int((screen.frame.height * scale).rounded())
        }
        return try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
    }

    static var hasPermission: Bool { CGPreflightScreenCaptureAccess() }
}

/// 鼠标所在的屏幕
func screenUnderMouse() -> NSScreen {
    let p = NSEvent.mouseLocation
    return NSScreen.screens.first { NSMouseInRect(p, $0.frame, false) } ?? NSScreen.main ?? NSScreen.screens[0]
}

/// 当前屏幕上普通窗口的位置（全局 AppKit 坐标），由前到后排列，用于悬停吸附
func visibleWindowFrames() -> [CGRect] {
    guard let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] else { return [] }
    let primaryHeight = NSScreen.screens.first?.frame.height ?? 0
    let ownPID = ProcessInfo.processInfo.processIdentifier
    var result: [CGRect] = []
    for info in list {
        guard (info[kCGWindowLayer as String] as? Int) == 0,
              (info[kCGWindowOwnerPID as String] as? Int32) != ownPID,
              let alpha = info[kCGWindowAlpha as String] as? Double, alpha > 0.01,
              let dict = info[kCGWindowBounds as String] as? NSDictionary,
              let cg = CGRect(dictionaryRepresentation: dict as CFDictionary),
              cg.width > 40, cg.height > 40 else { continue }
        result.append(CGRect(x: cg.minX, y: primaryHeight - cg.maxY, width: cg.width, height: cg.height))
    }
    return result
}

enum Output {
    static let writeQueue = DispatchQueue(label: "jietu.write", qos: .userInitiated)

    static func pngData(_ image: CGImage) -> Data? {
        let data = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(dest, image, nil)
        guard CGImageDestinationFinalize(dest) else { return nil }
        return data as Data
    }

    static func copy(_ image: CGImage) {
        let rep = NSBitmapImageRep(cgImage: image)
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.declareTypes([.png, .tiff], owner: nil)
        if let png = rep.representation(using: .png, properties: [:]) { pb.setData(png, forType: .png) }
        if let tiff = rep.tiffRepresentation { pb.setData(tiff, forType: .tiff) }
    }

    static func write(_ image: CGImage, to url: URL, completion: ((Bool) -> Void)? = nil) {
        writeQueue.async {
            var ok = false
            if let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) {
                CGImageDestinationAddImage(dest, image, nil)
                ok = CGImageDestinationFinalize(dest)
            }
            if let completion { DispatchQueue.main.async { completion(ok) } }
        }
    }

    static let stampFormatter: DateFormatter = {
        let f = DateFormatter()
        f.dateFormat = "yyyy-MM-dd HH.mm.ss"
        return f
    }()

    /// 保存到截图文件夹，返回文件地址
    @discardableResult
    static func saveToFolder(_ image: CGImage) -> URL {
        let folder = Prefs.saveFolder
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let base = "截图 \(stampFormatter.string(from: Date()))"
        var url = folder.appendingPathComponent(base + ".png")
        var i = 2
        while FileManager.default.fileExists(atPath: url.path) {
            url = folder.appendingPathComponent("\(base) (\(i)).png")
            i += 1
        }
        write(image, to: url)
        return url
    }
}

enum Prefs {
    private static let folderKey = "saveFolder"

    static var saveFolder: URL {
        get {
            if let path = UserDefaults.standard.string(forKey: folderKey) {
                return URL(fileURLWithPath: path, isDirectory: true)
            }
            return FileManager.default.urls(for: .picturesDirectory, in: .userDomainMask)[0]
                .appendingPathComponent("截图", isDirectory: true)
        }
        set { UserDefaults.standard.set(newValue.path, forKey: folderKey) }
    }
}

/// 截图失败时一定要给出反馈，不能静默
func reportCaptureError(_ error: Error) {
    let declined = (error as NSError).domain == SCStreamErrorDomain && (error as NSError).code == SCStreamError.userDeclined.rawValue
    if declined || !Capture.hasPermission {
        showPermissionAlert()
    } else {
        Toast.show("截图失败：\(error.localizedDescription)")
    }
}

func showPermissionAlert() {
    NSApp.activate(ignoringOtherApps: true)
    let alert = NSAlert()
    alert.messageText = "需要屏幕录制权限"
    alert.informativeText = "请在“系统设置 › 隐私与安全性 › 屏幕与系统录音”中允许“截图”，然后重新打开本应用。"
    alert.addButton(withTitle: "打开系统设置")
    alert.addButton(withTitle: "稍后")
    if alert.runModal() == .alertFirstButtonReturn {
        NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")!)
    }
}
