//! 可配置的全局快捷键。按键用 Carbon 键码和修饰键保存，和 Swift 版的存储格式一致。

use std::collections::HashMap;
use std::str::FromStr;

use global_hotkey::GlobalHotKeyManager;
use global_hotkey::hotkey::{Code, HotKey as GhKey, Modifiers};

pub const CONTROL: u32 = 4096;
pub const OPTION: u32 = 2048;
pub const SHIFT: u32 = 512;
pub const COMMAND: u32 = 256;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Action {
    Region,
    FullScreen,
    Continuous,
    Shoot,
}

impl Action {
    pub const ALL: [Action; 4] = [Action::Region, Action::FullScreen, Action::Continuous, Action::Shoot];

    fn raw(self) -> &'static str {
        match self {
            Action::Region => "region",
            Action::FullScreen => "fullScreen",
            Action::Continuous => "continuous",
            Action::Shoot => "shoot",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Action::Region => "区域截图",
            Action::FullScreen => "全屏截图",
            Action::Continuous => "开始或结束连续截图",
            Action::Shoot => "连续截图时截一张",
        }
    }

    /// 默认用 ⌃⌥ 加数字，很少和其他软件冲突。开发版用 6–9，不和已安装的版本冲突。
    pub fn default_key(self) -> HotKey {
        let dev = crate::prefs::is_dev();
        let code = match (self, dev) {
            (Action::Region, false) => 0x12,
            (Action::FullScreen, false) => 0x13,
            (Action::Continuous, false) => 0x14,
            (Action::Shoot, false) => 0x15,
            (Action::Region, true) => 0x16,
            (Action::FullScreen, true) => 0x1A,
            (Action::Continuous, true) => 0x1C,
            (Action::Shoot, true) => 0x19,
        };
        HotKey { code, mods: CONTROL | OPTION }
    }

    fn defaults_key(self) -> String {
        format!("hotkey.v2.{}", self.raw())
    }

    /// None 表示用户清除了这个快捷键
    pub fn key(self) -> Option<HotKey> {
        match crate::prefs::numbers(&self.defaults_key()) {
            Some(v) if v.len() == 2 => {
                if v[0] < 0.0 {
                    None
                } else {
                    Some(HotKey { code: v[0] as u32, mods: v[1] as u32 })
                }
            }
            _ => Some(self.default_key()),
        }
    }

    pub fn set_key(self, key: Option<HotKey>) {
        let v = match key {
            Some(k) => [k.code as f64, k.mods as f64],
            None => [-1.0, 0.0],
        };
        crate::prefs::set_numbers(&self.defaults_key(), Some(&v));
    }

    pub fn display(self) -> String {
        self.key().map(|k| k.display()).unwrap_or_else(|| "未设置".into())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct HotKey {
    /// Carbon 虚拟键码（kVK_*）
    pub code: u32,
    /// Carbon 修饰键（controlKey、optionKey、shiftKey、cmdKey）
    pub mods: u32,
}

impl HotKey {
    pub fn display(self) -> String {
        modifier_symbols(self.mods) + &key_name(self.code)
    }

    pub fn is_function_key(self) -> bool {
        is_function_key(self.code)
    }

    fn to_global(self) -> Option<GhKey> {
        Some(GhKey::new(Some(to_modifiers(self.mods)), code_of(self.code)?))
    }

    /// 菜单里显示的快捷键
    pub fn accelerator(self) -> Option<tray_icon::menu::accelerator::Accelerator> {
        Some(tray_icon::menu::accelerator::Accelerator::new(to_modifiers(self.mods), code_of(self.code)?))
    }

    /// 从窗口按键事件得到快捷键
    pub fn from_winit(key: winit::keyboard::KeyCode, mods: u32) -> Option<HotKey> {
        let code = Code::from_str(&format!("{key:?}")).ok()?;
        let carbon = TABLE.iter().find(|(_, c)| *c == code)?.0;
        Some(HotKey { code: carbon, mods })
    }
}

pub fn modifier_symbols(mods: u32) -> String {
    let mut s = String::new();
    if mods & CONTROL != 0 {
        s.push('⌃');
    }
    if mods & OPTION != 0 {
        s.push('⌥');
    }
    if mods & SHIFT != 0 {
        s.push('⇧');
    }
    if mods & COMMAND != 0 {
        s.push('⌘');
    }
    s
}

pub fn mods_from_winit(m: winit::keyboard::ModifiersState) -> u32 {
    let mut out = 0;
    if m.control_key() {
        out |= CONTROL;
    }
    if m.alt_key() {
        out |= OPTION;
    }
    if m.shift_key() {
        out |= SHIFT;
    }
    if m.super_key() {
        out |= COMMAND;
    }
    out
}

fn to_modifiers(mods: u32) -> Modifiers {
    let mut m = Modifiers::empty();
    if mods & CONTROL != 0 {
        m |= Modifiers::CONTROL;
    }
    if mods & OPTION != 0 {
        m |= Modifiers::ALT;
    }
    if mods & SHIFT != 0 {
        m |= Modifiers::SHIFT;
    }
    if mods & COMMAND != 0 {
        m |= Modifiers::META;
    }
    m
}

fn code_of(carbon: u32) -> Option<Code> {
    TABLE.iter().find(|(c, _)| *c == carbon).map(|(_, code)| *code)
}

fn is_function_key(carbon: u32) -> bool {
    special_name(carbon).is_some_and(|s| s.starts_with('F'))
}

fn special_name(carbon: u32) -> Option<&'static str> {
    Some(match carbon {
        0x24 => "↩",
        0x30 => "⇥",
        0x31 => "空格",
        0x33 => "⌫",
        0x75 => "⌦",
        0x35 => "⎋",
        0x7B => "←",
        0x7C => "→",
        0x7E => "↑",
        0x7D => "↓",
        0x73 => "↖",
        0x77 => "↘",
        0x74 => "⇞",
        0x79 => "⇟",
        0x7A => "F1",
        0x78 => "F2",
        0x63 => "F3",
        0x76 => "F4",
        0x60 => "F5",
        0x61 => "F6",
        0x62 => "F7",
        0x64 => "F8",
        0x65 => "F9",
        0x6D => "F10",
        0x67 => "F11",
        0x6F => "F12",
        0x69 => "F13",
        0x6B => "F14",
        0x71 => "F15",
        0x6A => "F16",
        0x40 => "F17",
        0x4F => "F18",
        0x50 => "F19",
        0x5A => "F20",
        _ => return None,
    })
}

pub fn key_name(carbon: u32) -> String {
    if let Some(s) = special_name(carbon) {
        return s.into();
    }
    if let Some(c) = layout_character(carbon) {
        return c.to_uppercase();
    }
    // 没法按布局翻译时退回美式键盘上的字符
    match code_of(carbon) {
        Some(code) => {
            let name = format!("{code:?}");
            name.trim_start_matches("Key").trim_start_matches("Digit").to_string()
        }
        None => format!("#{carbon}"),
    }
}

/// 用当前键盘布局把键码翻译成字符
#[cfg(target_os = "macos")]
fn layout_character(carbon: u32) -> Option<String> {
    use std::ffi::c_void;
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> *mut c_void;
        fn TISGetInputSourceProperty(source: *mut c_void, key: *const c_void) -> *const c_void;
        static kTISPropertyUnicodeKeyLayoutData: *const c_void;
        fn LMGetKbdType() -> u8;
        fn UCKeyTranslate(
            layout: *const c_void,
            code: u16,
            action: u16,
            modifiers: u32,
            kbd_type: u32,
            options: u32,
            dead: *mut u32,
            max: usize,
            len: *mut usize,
            chars: *mut u16,
        ) -> i32;
        fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
        fn CFRelease(obj: *const c_void);
    }
    unsafe {
        let source = TISCopyCurrentASCIICapableKeyboardLayoutInputSource();
        if source.is_null() {
            return None;
        }
        let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData);
        let result = if data.is_null() {
            None
        } else {
            let layout = CFDataGetBytePtr(data);
            let mut dead = 0u32;
            let mut chars = [0u16; 4];
            let mut len = 0usize;
            // kUCKeyActionDisplay = 3，kUCKeyTranslateNoDeadKeysBit = 0
            let status = UCKeyTranslate(
                layout.cast(),
                carbon as u16,
                3,
                0,
                LMGetKbdType() as u32,
                1,
                &mut dead,
                chars.len(),
                &mut len,
                chars.as_mut_ptr(),
            );
            (status == 0 && len > 0).then(|| String::from_utf16_lossy(&chars[..len]))
        };
        CFRelease(source);
        result.filter(|s| !s.trim().is_empty())
    }
}

#[cfg(not(target_os = "macos"))]
fn layout_character(_carbon: u32) -> Option<String> {
    None
}

/// Carbon 键码和 W3C 键名的对照
const TABLE: &[(u32, Code)] = &[
    (0x00, Code::KeyA),
    (0x01, Code::KeyS),
    (0x02, Code::KeyD),
    (0x03, Code::KeyF),
    (0x04, Code::KeyH),
    (0x05, Code::KeyG),
    (0x06, Code::KeyZ),
    (0x07, Code::KeyX),
    (0x08, Code::KeyC),
    (0x09, Code::KeyV),
    (0x0B, Code::KeyB),
    (0x0C, Code::KeyQ),
    (0x0D, Code::KeyW),
    (0x0E, Code::KeyE),
    (0x0F, Code::KeyR),
    (0x10, Code::KeyY),
    (0x11, Code::KeyT),
    (0x12, Code::Digit1),
    (0x13, Code::Digit2),
    (0x14, Code::Digit3),
    (0x15, Code::Digit4),
    (0x16, Code::Digit6),
    (0x17, Code::Digit5),
    (0x18, Code::Equal),
    (0x19, Code::Digit9),
    (0x1A, Code::Digit7),
    (0x1B, Code::Minus),
    (0x1C, Code::Digit8),
    (0x1D, Code::Digit0),
    (0x1E, Code::BracketRight),
    (0x1F, Code::KeyO),
    (0x20, Code::KeyU),
    (0x21, Code::BracketLeft),
    (0x22, Code::KeyI),
    (0x23, Code::KeyP),
    (0x24, Code::Enter),
    (0x25, Code::KeyL),
    (0x26, Code::KeyJ),
    (0x27, Code::Quote),
    (0x28, Code::KeyK),
    (0x29, Code::Semicolon),
    (0x2A, Code::Backslash),
    (0x2B, Code::Comma),
    (0x2C, Code::Slash),
    (0x2D, Code::KeyN),
    (0x2E, Code::KeyM),
    (0x2F, Code::Period),
    (0x30, Code::Tab),
    (0x31, Code::Space),
    (0x32, Code::Backquote),
    (0x33, Code::Backspace),
    (0x35, Code::Escape),
    (0x41, Code::NumpadDecimal),
    (0x43, Code::NumpadMultiply),
    (0x45, Code::NumpadAdd),
    (0x4B, Code::NumpadDivide),
    (0x4C, Code::NumpadEnter),
    (0x4E, Code::NumpadSubtract),
    (0x51, Code::NumpadEqual),
    (0x52, Code::Numpad0),
    (0x53, Code::Numpad1),
    (0x54, Code::Numpad2),
    (0x55, Code::Numpad3),
    (0x56, Code::Numpad4),
    (0x57, Code::Numpad5),
    (0x58, Code::Numpad6),
    (0x59, Code::Numpad7),
    (0x5B, Code::Numpad8),
    (0x5C, Code::Numpad9),
    (0x7A, Code::F1),
    (0x78, Code::F2),
    (0x63, Code::F3),
    (0x76, Code::F4),
    (0x60, Code::F5),
    (0x61, Code::F6),
    (0x62, Code::F7),
    (0x64, Code::F8),
    (0x65, Code::F9),
    (0x6D, Code::F10),
    (0x67, Code::F11),
    (0x6F, Code::F12),
    (0x69, Code::F13),
    (0x6B, Code::F14),
    (0x71, Code::F15),
    (0x6A, Code::F16),
    (0x40, Code::F17),
    (0x4F, Code::F18),
    (0x50, Code::F19),
    (0x5A, Code::F20),
    (0x73, Code::Home),
    (0x74, Code::PageUp),
    (0x75, Code::Delete),
    (0x77, Code::End),
    (0x79, Code::PageDown),
    (0x7B, Code::ArrowLeft),
    (0x7C, Code::ArrowRight),
    (0x7D, Code::ArrowDown),
    (0x7E, Code::ArrowUp),
];

/// 管理常驻快捷键（区域、全屏、连续开关）；“截一张”只在连续截图期间注册
pub struct Bindings {
    manager: GlobalHotKeyManager,
    registered: HashMap<u32, (Action, GhKey)>,
    pub failed: Vec<Action>,
    suspended: bool,
    shoot_active: bool,
}

impl Bindings {
    pub fn new() -> Result<Bindings, String> {
        let manager = GlobalHotKeyManager::new().map_err(|e| e.to_string())?;
        Ok(Bindings { manager, registered: HashMap::new(), failed: Vec::new(), suspended: false, shoot_active: false })
    }

    pub fn action_for(&self, id: u32) -> Option<Action> {
        self.registered.get(&id).map(|(a, _)| *a)
    }

    pub fn reload(&mut self) {
        for (_, (_, k)) in self.registered.drain() {
            let _ = self.manager.unregister(k);
        }
        self.failed.clear();
        if self.suspended {
            return;
        }
        let mut actions = vec![Action::Region, Action::FullScreen, Action::Continuous];
        if self.shoot_active {
            actions.push(Action::Shoot);
        }
        for a in actions {
            let Some(key) = a.key() else { continue };
            let Some(gk) = key.to_global() else {
                self.failed.push(a);
                continue;
            };
            match self.manager.register(gk) {
                Ok(()) => {
                    self.registered.insert(gk.id(), (a, gk));
                }
                Err(e) => {
                    crate::log::write(&format!("注册快捷键 {} 失败：{e}", key.display()));
                    self.failed.push(a);
                }
            }
        }
    }

    /// 录制快捷键时暂停，避免按下的组合直接触发截图
    pub fn suspend(&mut self, on: bool) {
        self.suspended = on;
        self.reload();
    }

    pub fn set_shoot_active(&mut self, on: bool) {
        self.shoot_active = on;
        self.reload();
    }

    /// 检查一个组合当前能否注册（不影响已注册的快捷键）
    pub fn is_available(&self, key: HotKey) -> bool {
        if self.registered.values().any(|(a, _)| a.key() == Some(key)) {
            return true;
        }
        let Some(gk) = key.to_global() else { return false };
        match self.manager.register(gk) {
            Ok(()) => {
                let _ = self.manager.unregister(gk);
                true
            }
            Err(_) => false,
        }
    }

    pub fn failure_message(&self) -> Option<String> {
        if self.failed.is_empty() {
            return None;
        }
        let names: Vec<String> = self.failed.iter().map(|a| format!("{}（{}）", a.title(), a.display())).collect();
        Some(format!("快捷键被占用：{}，请在设置里更换", names.join("、")))
    }
}
