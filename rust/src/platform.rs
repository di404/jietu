//! 平台相关的窗口和系统操作。macOS 用 AppKit，其他平台尽量用 winit 自带的功能。

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// 截图遮罩：盖住菜单栏和程序坞
    Overlay,
    /// 提示气泡：不接收鼠标
    Toast,
    /// 钉在桌面的图片
    Pin,
    /// 连续截图的区域边框：不接收鼠标
    Border,
    /// 连续截图的悬浮控制条
    Hud,
}

#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(not(target_os = "macos"))]
pub use other::*;

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::RefCell;

    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{MainThreadMarker, msg_send};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationOptions, NSGraphicsContext, NSImage, NSImageSymbolConfiguration,
        NSRunningApplication, NSView, NSWindow, NSWindowCollectionBehavior, NSWorkspace,
    };
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGColorSpace, CGContext, CGEvent, CGImageAlphaInfo, CGImageByteOrderInfo,
        kCGColorSpaceSRGB,
    };
    use objc2_foundation::{NSArray, NSString};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;

    use super::Style;

    thread_local! {
        static PREVIOUS_APP: RefCell<Option<Retained<NSRunningApplication>>> = const { RefCell::new(None) };
    }

    pub fn ns_window(window: &Window) -> Option<Retained<NSWindow>> {
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(h) = handle.as_raw() else { return None };
        let view: &NSView = unsafe { h.ns_view.cast().as_ref() };
        view.window()
    }

    pub fn configure(window: &Window, style: Style) {
        let Some(w) = ns_window(window) else { return };
        let all_spaces = NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary;
        match style {
            Style::Overlay => {
                // NSScreenSaverWindowLevel
                w.setLevel(1000);
                w.setHasShadow(false);
                w.setCollectionBehavior(
                    all_spaces | NSWindowCollectionBehavior::Stationary | NSWindowCollectionBehavior::IgnoresCycle,
                );
            }
            Style::Toast => {
                // NSStatusWindowLevel
                w.setLevel(25);
                w.setHasShadow(true);
                w.setIgnoresMouseEvents(true);
                w.setCollectionBehavior(all_spaces | NSWindowCollectionBehavior::IgnoresCycle);
            }
            Style::Pin => {
                // NSFloatingWindowLevel
                w.setLevel(3);
                w.setHasShadow(true);
                w.setCollectionBehavior(all_spaces);
            }
            Style::Border => {
                w.setLevel(25);
                w.setHasShadow(false);
                w.setIgnoresMouseEvents(true);
                w.setCollectionBehavior(
                    all_spaces | NSWindowCollectionBehavior::Stationary | NSWindowCollectionBehavior::IgnoresCycle,
                );
            }
            Style::Hud => {
                w.setLevel(25);
                w.setHasShadow(true);
                w.setCollectionBehavior(all_spaces | NSWindowCollectionBehavior::IgnoresCycle);
            }
        }
    }

    /// 找到 wgpu 建的 CAMetalLayer，设置它的色彩空间
    pub fn set_color_space(window: &Window, cs: &CGColorSpace) {
        fn visit(layer: &AnyObject, cs: &CGColorSpace) {
            if layer.class().name().to_str().is_ok_and(|n| n.contains("MetalLayer")) {
                let _: () = unsafe { msg_send![layer, setColorspace: cs] };
            }
            let subs: Option<Retained<NSArray<AnyObject>>> = unsafe { msg_send![layer, sublayers] };
            for sub in subs.iter().flat_map(|a| a.iter()) {
                visit(&sub, cs);
            }
        }
        let Ok(handle) = window.window_handle() else { return };
        let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
        let view: &NSView = unsafe { h.ns_view.cast().as_ref() };
        let layer: Option<Retained<AnyObject>> = unsafe { msg_send![view, layer] };
        if let Some(layer) = layer {
            visit(&layer, cs);
        }
    }

    /// 让窗口留在屏幕上，但完全透明、不接收鼠标。
    /// 这样随时能在上面画（wgpu 不在不可见的窗口上画），显示时也不用等系统更新可见状态。
    pub fn park(window: &Window) {
        let Some(w) = ns_window(window) else { return };
        w.setAlphaValue(0.0);
        w.setIgnoresMouseEvents(true);
        w.orderFrontRegardless();
    }

    pub fn show(window: &Window, focus: bool, click_through: bool) {
        let Some(w) = ns_window(window) else { return };
        w.setIgnoresMouseEvents(click_through);
        w.setAlphaValue(1.0);
        w.orderFrontRegardless();
        if focus {
            activate();
            w.makeKeyWindow();
        }
    }

    /// 给窗口里的几块区域设置悬停说明（系统提示框）。`rects` 以点为单位、原点在左上角。
    pub fn set_tooltips(window: &Window, rects: &[([f64; 4], String)]) {
        let Ok(handle) = window.window_handle() else { return };
        let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
        let view: &NSView = unsafe { h.ns_view.cast().as_ref() };
        view.removeAllToolTips();
        let height = view.bounds().size.height;
        let flipped = view.isFlipped();
        for (r, text) in rects {
            let y = if flipped { r[1] } else { height - r[1] - r[3] };
            let rect = CGRect::new(CGPoint::new(r[0], y), CGSize::new(r[2], r[3]));
            // 提示框的拥有者没有实现回调时，系统显示它的 description，字符串的 description 就是它自己
            let owner = NSString::from_str(text);
            let _: isize = unsafe { msg_send![view, addToolTipRect: rect, owner: &*owner, userData: std::ptr::null_mut::<std::ffi::c_void>()] };
            // 系统不会持有 owner，要让它一直存在
            std::mem::forget(owner);
        }
    }

    #[link(name = "ServiceManagement", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        fn NSBeep();
    }

    pub fn beep() {
        unsafe { NSBeep() };
    }

    fn login_service() -> Option<Retained<AnyObject>> {
        let cls = objc2::runtime::AnyClass::get(c"SMAppService")?;
        unsafe { msg_send![cls, mainAppService] }
    }

    /// 是否设置了登录时自动打开
    pub fn login_item_enabled() -> bool {
        let Some(s) = login_service() else { return false };
        // SMAppServiceStatusEnabled = 1
        let status: isize = unsafe { msg_send![&*s, status] };
        status == 1
    }

    pub fn set_login_item(on: bool) -> Result<(), String> {
        let s = login_service().ok_or("系统不支持登录项")?;
        let mut err: *mut objc2_foundation::NSError = std::ptr::null_mut();
        let ok: bool = if on {
            unsafe { msg_send![&*s, registerAndReturnError: &mut err] }
        } else {
            unsafe { msg_send![&*s, unregisterAndReturnError: &mut err] }
        };
        if ok {
            Ok(())
        } else if let Some(e) = unsafe { err.as_ref() } {
            Err(e.localizedDescription().to_string())
        } else {
            Err("设置登录项失败".into())
        }
    }

    /// 点击窗口时不激活本程序，焦点留在原来的应用（像 NSPanel 的 nonactivatingPanel）
    pub fn prevent_activation(window: &Window) {
        let Some(w) = ns_window(window) else { return };
        let sel = objc2::sel!(_setPreventsActivation:);
        let responds: bool = unsafe { msg_send![&*w, respondsToSelector: sel] };
        if responds {
            let _: () = unsafe { msg_send![&*w, _setPreventsActivation: true] };
        }
    }

    pub fn set_click_through(window: &Window, on: bool) {
        if let Some(w) = ns_window(window) {
            w.setIgnoresMouseEvents(on);
        }
    }

    pub fn set_alpha(window: &Window, alpha: f64) {
        if let Some(w) = ns_window(window) {
            w.setAlphaValue(alpha);
        }
    }

    /// 窗口在屏幕上的编号，用来在截图时排除自己的窗口
    pub fn window_number(window: &Window) -> u32 {
        ns_window(window).map(|w| w.windowNumber() as u32).unwrap_or(0)
    }

    pub fn activate() {
        let mtm = MainThreadMarker::new().unwrap();
        #[allow(deprecated)]
        NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    }

    /// 弹出带应用图标的系统对话框，`ok` 是默认按钮，点了它返回 true
    pub fn confirm(warning: bool, title: &str, text: &str, ok: &str, cancel: &str) -> bool {
        use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSAlertStyle};
        let mtm = MainThreadMarker::new().unwrap();
        activate();
        let a = NSAlert::new(mtm);
        a.setAlertStyle(if warning { NSAlertStyle::Warning } else { NSAlertStyle::Informational });
        a.setMessageText(&NSString::from_str(title));
        a.setInformativeText(&NSString::from_str(text));
        a.addButtonWithTitle(&NSString::from_str(ok));
        // Esc 等于点取消
        a.addButtonWithTitle(&NSString::from_str(cancel)).setKeyEquivalent(&NSString::from_str("\u{1b}"));
        a.runModal() == NSAlertFirstButtonReturn
    }

    /// 记下截图前在前台的应用，截完把焦点还给它
    pub fn remember_frontmost() {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication();
        let mine = NSRunningApplication::currentApplication();
        let app = app.filter(|a| a.processIdentifier() != mine.processIdentifier());
        PREVIOUS_APP.with(|p| *p.borrow_mut() = app);
    }

    pub fn restore_frontmost() {
        if let Some(app) = PREVIOUS_APP.with(|p| p.borrow_mut().take()) {
            #[allow(deprecated)]
            app.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps);
        }
    }

    /// 鼠标位置，全局坐标（点），原点在主屏幕左上角
    pub fn mouse_location() -> (f64, f64) {
        let e = CGEvent::new(None);
        let p = CGEvent::location(e.as_deref());
        (p.x, p.y)
    }

    pub fn has_permission() -> bool {
        objc2_core_graphics::CGPreflightScreenCaptureAccess()
    }

    pub fn request_permission() {
        objc2_core_graphics::CGRequestScreenCaptureAccess();
    }

    pub fn open_privacy_settings() {
        let _ = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")
            .spawn();
    }

    pub fn open_folder(p: &std::path::Path) {
        let _ = std::process::Command::new("open").arg(p).spawn();
    }

    /// 把 SF Symbols 图标画成白色图片（用透明度表示形状），返回物理像素尺寸和 RGBA
    pub fn symbol_image(name: &str, point_size: f64, scale: f64) -> Option<(u32, u32, Vec<u8>)> {
        let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)?;
        let cfg = NSImageSymbolConfiguration::configurationWithPointSize_weight(point_size, unsafe {
            objc2_app_kit::NSFontWeightRegular
        });
        let img = img.imageWithSymbolConfiguration(&cfg)?;
        let size = img.size();
        let w = (size.width * scale).ceil().max(1.0) as usize;
        let h = (size.height * scale).ceil().max(1.0) as usize;
        let mut buf = vec![0u8; w * h * 4];
        let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
        let info = CGImageByteOrderInfo::Order32Big.0 | CGImageAlphaInfo::PremultipliedLast.0;
        let ctx = unsafe { CGBitmapContextCreate(buf.as_mut_ptr().cast(), w, h, 8, w * 4, srgb.as_deref(), info) }?;
        CGContext::scale_ctm(Some(&ctx), scale, scale);
        let ns_ctx = NSGraphicsContext::graphicsContextWithCGContext_flipped(&ctx, false);
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&ns_ctx));
        img.drawInRect(CGRect::new(CGPoint::new(0.0, 0.0), size));
        NSGraphicsContext::restoreGraphicsState_class();
        drop(ctx);
        // 只取透明度，颜色由调用方决定
        for px in buf.chunks_exact_mut(4) {
            let a = px[3];
            px[0] = 255;
            px[1] = 255;
            px[2] = 255;
            px[3] = a;
        }
        Some((w as u32, h as u32, buf))
    }
}

#[cfg(not(target_os = "macos"))]
mod other {
    use winit::window::Window;

    use super::Style;

    pub fn configure(window: &Window, style: Style) {
        use winit::window::WindowLevel;
        window.set_window_level(WindowLevel::AlwaysOnTop);
        if matches!(style, Style::Toast | Style::Border) {
            let _ = window.set_cursor_hittest(false);
        }
    }

    pub fn park(window: &Window) {
        window.set_visible(false);
    }

    pub fn show(window: &Window, focus: bool, click_through: bool) {
        window.set_visible(true);
        let _ = window.set_cursor_hittest(!click_through);
        if focus {
            window.focus_window();
        }
    }

    pub fn set_click_through(window: &Window, on: bool) {
        let _ = window.set_cursor_hittest(!on);
    }

    pub fn set_alpha(_window: &Window, _alpha: f64) {}

    pub fn prevent_activation(_window: &Window) {}

    pub fn beep() {}

    pub fn login_item_enabled() -> bool {
        false
    }

    pub fn set_login_item(_on: bool) -> Result<(), String> {
        Err("这个系统上还不支持".into())
    }

    pub fn set_tooltips(_window: &Window, _rects: &[([f64; 4], String)]) {}

    pub fn window_number(_window: &Window) -> u32 {
        0
    }

    pub fn activate() {}

    /// 弹出两个按钮的对话框，点了 `ok` 返回 true
    pub fn confirm(warning: bool, title: &str, text: &str, ok: &str, cancel: &str) -> bool {
        let r = rfd::MessageDialog::new()
            .set_level(if warning { rfd::MessageLevel::Warning } else { rfd::MessageLevel::Info })
            .set_title(title)
            .set_description(text)
            .set_buttons(rfd::MessageButtons::OkCancelCustom(ok.into(), cancel.into()))
            .show();
        matches!(r, rfd::MessageDialogResult::Ok) || matches!(&r, rfd::MessageDialogResult::Custom(s) if s == ok)
    }
    pub fn remember_frontmost() {}
    pub fn restore_frontmost() {}

    pub fn mouse_location() -> (f64, f64) {
        (0.0, 0.0)
    }

    pub fn has_permission() -> bool {
        true
    }

    pub fn request_permission() {}

    pub fn open_privacy_settings() {}

    pub fn open_folder(p: &std::path::Path) {
        #[cfg(target_os = "windows")]
        let cmd = "explorer";
        #[cfg(not(target_os = "windows"))]
        let cmd = "xdg-open";
        let _ = std::process::Command::new(cmd).arg(p).spawn();
    }

    pub fn symbol_image(_name: &str, _point_size: f64, _scale: f64) -> Option<(u32, u32, Vec<u8>)> {
        None
    }
}

/// 屏幕去掉菜单栏和程序坞后的区域，全局坐标（点），原点在主屏幕左上角
#[cfg(target_os = "macos")]
pub fn visible_frame(display: u32) -> Option<[f64; 4]> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSScreen;
    use objc2_foundation::{NSNumber, NSString};
    let mtm = MainThreadMarker::new()?;
    let screens = NSScreen::screens(mtm);
    let primary_h = screens.firstObject()?.frame().size.height;
    for s in screens.iter() {
        let desc = s.deviceDescription();
        let num = desc.objectForKey(&NSString::from_str("NSScreenNumber"));
        let Some(num) = num.and_then(|n| n.downcast::<NSNumber>().ok()) else { continue };
        if num.as_u32() == display {
            let vf = s.visibleFrame();
            return Some([vf.origin.x, primary_h - vf.origin.y - vf.size.height, vf.size.width, vf.size.height]);
        }
    }
    None
}

#[cfg(not(target_os = "macos"))]
pub fn visible_frame(_display: u32) -> Option<[f64; 4]> {
    None
}
