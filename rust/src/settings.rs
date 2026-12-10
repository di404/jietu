//! 设置窗口：保存位置、登录时打开、快捷键。

use std::sync::Arc;

use egui::{Align2, Color32, CursorIcon, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Theme, Window};

use crate::gfx::{Gpu, Host};
use crate::hotkeys::{self, Action, Bindings, HotKey};

const WIDTH: f32 = 440.0;
const LABEL_W: f32 = 56.0;
const RECORDER: Vec2 = Vec2::new(150.0, 26.0);

struct Palette {
    bg: Color32,
    text: Color32,
    secondary: Color32,
    tertiary: Color32,
    control: Color32,
    button: Color32,
    button_hover: Color32,
    border: Color32,
    accent: Color32,
    red: Color32,
}

impl Palette {
    fn new(dark: bool) -> Palette {
        if dark {
            Palette {
                bg: Color32::from_rgb(40, 40, 40),
                text: Color32::from_white_alpha(217),
                secondary: Color32::from_white_alpha(140),
                tertiary: Color32::from_white_alpha(64),
                control: Color32::from_rgb(30, 30, 30),
                button: Color32::from_white_alpha(40),
                button_hover: Color32::from_white_alpha(56),
                border: Color32::from_white_alpha(30),
                accent: Color32::from_rgb(10, 132, 255),
                red: Color32::from_rgb(255, 69, 58),
            }
        } else {
            Palette {
                bg: Color32::from_rgb(236, 236, 236),
                text: Color32::from_black_alpha(217),
                secondary: Color32::from_black_alpha(128),
                tertiary: Color32::from_black_alpha(64),
                control: Color32::WHITE,
                button: Color32::WHITE,
                button_hover: Color32::from_rgb(246, 246, 246),
                border: Color32::from_black_alpha(36),
                accent: Color32::from_rgb(0, 122, 255),
                red: Color32::from_rgb(255, 59, 48),
            }
        }
    }
}

/// 窗口要 App 去做的事
pub enum SettingsEffect {
    /// 快捷键改了，更新菜单
    HotKeysChanged,
}

pub struct Settings {
    pub host: Host,
    recording: Option<Action>,
    live_mods: u32,
    message: Option<String>,
    login: bool,
    hover_recorder: Option<Action>,
    pending: Option<Pending>,
    height: f32,
}

#[derive(Clone, Copy)]
enum Pending {
    Folder,
    Login,
    Reset,
    Clear(Action),
    Record(Action),
    Stop,
}

fn mods_of(m: ModifiersState) -> u32 {
    let mut r = 0;
    if m.control_key() {
        r |= hotkeys::CONTROL;
    }
    if m.alt_key() {
        r |= hotkeys::OPTION;
    }
    if m.shift_key() {
        r |= hotkeys::SHIFT;
    }
    if m.super_key() {
        r |= hotkeys::COMMAND;
    }
    r
}

/// 路径太长时把中间换成省略号
fn truncate_middle(ui: &egui::Ui, text: &str, font: &FontId, max: f32) -> String {
    let width = |t: &str| ui.fonts_mut(|f| f.layout_no_wrap(t.into(), font.clone(), Color32::WHITE).size().x);
    if width(text) <= max {
        return text.into();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut keep = chars.len();
    while keep > 4 {
        keep -= 1;
        let head = keep / 2;
        let tail = keep - head;
        let s: String = chars[..head].iter().chain(['…'].iter()).chain(chars[chars.len() - tail..].iter()).collect();
        if width(&s) <= max {
            return s;
        }
    }
    "…".into()
}

fn tilde(p: &std::path::Path) -> String {
    let s = p.to_string_lossy().to_string();
    match std::env::var("HOME") {
        Ok(h) if s.starts_with(&h) => format!("~{}", &s[h.len()..]),
        _ => s,
    }
}

impl Settings {
    pub fn new(el: &ActiveEventLoop, gpu: &Gpu, area: [f64; 4]) -> Result<Settings, String> {
        // 没有提示文字时的高度，和 paint 里的排版一致
        let height = 22.0 + 24.0 + 14.0 + 24.0 + 14.0 + 4.0 * RECORDER.y + 3.0 * 8.0 + 10.0 + 19.0 + 22.0;
        let attrs = Window::default_attributes()
            .with_title("截图设置")
            .with_visible(false)
            .with_resizable(false)
            .with_enabled_buttons(winit::window::WindowButtons::CLOSE)
            .with_inner_size(LogicalSize::new(WIDTH as f64, height as f64))
            .with_position(LogicalPosition::new(
                area[0] + (area[2] - WIDTH as f64) / 2.0,
                area[1] + area[3] * 0.25,
            ));
        let window = Arc::new(el.create_window(attrs).map_err(|e| e.to_string())?);
        let mut host = Host::new(gpu, window, None);
        host.reveal_after_paint(true, false);
        Ok(Settings {
            host,
            recording: None,
            live_mods: 0,
            message: None,
            login: crate::platform::login_item_enabled(),
            hover_recorder: None,
            pending: None,
            height,
        })
    }

    pub fn focus(&mut self) {
        self.host.reveal_after_paint(true, false);
    }

    /// 处理窗口事件。返回 true 表示窗口要关掉。
    pub fn window_event(
        &mut self,
        gpu: &Gpu,
        bindings: &mut Bindings,
        event: &WindowEvent,
        effects: &mut Vec<SettingsEffect>,
    ) -> bool {
        // 录制快捷键时按键不交给界面
        if let Some(action) = self.recording {
            match event {
                WindowEvent::ModifiersChanged(m) => {
                    self.live_mods = mods_of(m.state());
                    self.host.window.request_redraw();
                }
                WindowEvent::KeyboardInput { event: k, .. } if k.state == ElementState::Pressed => {
                    if let PhysicalKey::Code(code) = k.physical_key {
                        self.record_key(bindings, action, code, effects);
                    }
                    self.host.window.request_redraw();
                    return false;
                }
                WindowEvent::KeyboardInput { .. } => return false,
                WindowEvent::Focused(false) => self.stop(bindings),
                _ => {}
            }
        }
        self.host.on_event(gpu, event);
        match event {
            WindowEvent::CloseRequested => {
                self.stop(bindings);
                return true;
            }
            WindowEvent::ThemeChanged(_) => self.host.window.request_redraw(),
            WindowEvent::RedrawRequested => {
                self.paint(gpu, bindings);
                self.run_pending(bindings, effects);
            }
            _ => {}
        }
        false
    }

    fn record_key(&mut self, bindings: &mut Bindings, action: Action, code: KeyCode, effects: &mut Vec<SettingsEffect>) {
        let mods = self.live_mods;
        if mods == 0 && code == KeyCode::Escape {
            self.stop(bindings);
            return;
        }
        if mods == 0 && (code == KeyCode::Backspace || code == KeyCode::Delete) {
            action.set_key(None);
            effects.push(SettingsEffect::HotKeysChanged);
            self.stop(bindings);
            return;
        }
        let Some(key) = HotKey::from_winit(code, mods) else {
            crate::platform::beep();
            return;
        };
        if mods & (hotkeys::CONTROL | hotkeys::OPTION | hotkeys::COMMAND) == 0 && !key.is_function_key() {
            crate::platform::beep();
            self.message = Some("快捷键需要包含 ⌃、⌥ 或 ⌘ 中的至少一个（F1–F20 可以单独使用）。".into());
            return;
        }
        if let Some(other) = Action::ALL.iter().find(|a| **a != action && a.key() == Some(key)) {
            crate::platform::beep();
            self.message = Some(format!("{} 已经用于“{}”。", key.display(), other.title()));
            return;
        }
        action.set_key(Some(key));
        effects.push(SettingsEffect::HotKeysChanged);
        self.stop(bindings);
    }

    fn start(&mut self, bindings: &mut Bindings, action: Action) {
        self.recording = Some(action);
        self.live_mods = 0;
        self.message = None;
        bindings.suspend(true);
    }

    fn stop(&mut self, bindings: &mut Bindings) {
        let Some(action) = self.recording.take() else { return };
        bindings.suspend(false);
        if let Some(key) = action.key() {
            let ok = if action == Action::Shoot { bindings.is_available(key) } else { !bindings.failed.contains(&action) };
            if !ok {
                self.message = Some(format!("{} 被其他程序占用了，请换一个组合。", key.display()));
            }
        }
        self.host.window.request_redraw();
    }

    fn run_pending(&mut self, bindings: &mut Bindings, effects: &mut Vec<SettingsEffect>) {
        let Some(p) = self.pending.take() else { return };
        self.host.window.request_redraw();
        match p {
            Pending::Folder => {
                let picked = rfd::FileDialog::new()
                    .set_directory(crate::prefs::save_folder())
                    .set_parent(&*self.host.window)
                    .pick_folder();
                if let Some(dir) = picked {
                    crate::prefs::set_save_folder(&dir);
                }
            }
            Pending::Login => {
                let want = !self.login;
                if let Err(e) = crate::platform::set_login_item(want) {
                    rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Warning)
                        .set_title("无法更改登录项")
                        .set_description(e)
                        .set_parent(&*self.host.window)
                        .show();
                }
                self.login = crate::platform::login_item_enabled();
            }
            Pending::Reset => {
                self.stop(bindings);
                for a in Action::ALL {
                    a.set_key(Some(a.default_key()));
                }
                bindings.reload();
                effects.push(SettingsEffect::HotKeysChanged);
                self.message = if bindings.failed.is_empty() {
                    None
                } else {
                    let names: Vec<String> = bindings.failed.iter().map(|a| a.display()).collect();
                    Some(format!("以下快捷键被其他程序占用：{}", names.join("、")))
                };
            }
            Pending::Clear(a) => {
                a.set_key(None);
                bindings.reload();
                effects.push(SettingsEffect::HotKeysChanged);
                self.message = None;
            }
            Pending::Record(a) => self.start(bindings, a),
            Pending::Stop => self.stop(bindings),
        }
    }

    fn paint(&mut self, gpu: &Gpu, _bindings: &Bindings) {
        let dark = self.host.window.theme() != Some(Theme::Light);
        let pal = Palette::new(dark);
        let Settings { host, recording, live_mods, message, login, hover_recorder, pending, height, .. } = self;
        let mut content_bottom = 0.0;
        host.paint(gpu, false, |ctx| {
            ctx.root_ui(|ui| {
                let p = ui.painter().clone();
                let full = ctx.content_rect();
                p.rect_filled(full, 0, pal.bg);
                let body = crate::fonts::regular(13.0);
                let left = 24.0;
                let field_x = left + LABEL_W + 14.0;
                let right = WIDTH - 24.0;
                let label = |y: f32, h: f32, t: &str| {
                    p.text(Pos2::new(field_x - 14.0, y + h / 2.0), Align2::RIGHT_CENTER, t, body.clone(), pal.secondary);
                };
                let mut button = |ui: &mut egui::Ui, rect: Rect, text: &str, font: FontId| -> bool {
                    let r = ui.interact(rect, ui.id().with(text), Sense::click());
                    let fill = if r.hovered() { pal.button_hover } else { pal.button };
                    if !dark {
                        p.rect_filled(rect.translate(Vec2::new(0.0, 0.5)), 5, Color32::from_black_alpha(30));
                    }
                    p.rect(rect, 5, fill, Stroke::new(if dark { 0.0 } else { 0.5 }, pal.border), StrokeKind::Inside);
                    p.text(rect.center(), Align2::CENTER_CENTER, text, font, pal.text);
                    r.clicked()
                };
                let text_w = |t: &str, f: &FontId| ctx.fonts_mut(|fs| fs.layout_no_wrap(t.into(), f.clone(), Color32::WHITE).size().x);

                // 保存位置
                let mut y = 22.0;
                let row_h = 24.0;
                label(y, row_h, "保存位置");
                let change_w = text_w("更改…", &body) + 24.0;
                let change = Rect::from_min_size(Pos2::new(right - change_w, y + 1.0), Vec2::new(change_w, 22.0));
                let folder = crate::prefs::save_folder();
                let path = truncate_middle(ui, &tilde(&folder), &body, change.min.x - 8.0 - field_x);
                let path_rect = Rect::from_min_max(Pos2::new(field_x, y), Pos2::new(change.min.x - 8.0, y + row_h));
                p.text(Pos2::new(field_x, y + row_h / 2.0), Align2::LEFT_CENTER, path, body.clone(), pal.secondary);
                ui.interact(path_rect, ui.id().with("path"), Sense::hover()).on_hover_text(folder.to_string_lossy());
                if button(ui, change, "更改…", body.clone()) {
                    *pending = Some(Pending::Folder);
                }

                // 登录时打开
                y += row_h + 14.0;
                label(y, row_h, "启动");
                let box_r = Rect::from_min_size(Pos2::new(field_x, y + (row_h - 14.0) / 2.0), Vec2::splat(14.0));
                let login_text = "登录时自动打开";
                let hit = Rect::from_min_max(box_r.min, Pos2::new(field_x + 22.0 + text_w(login_text, &body), box_r.max.y));
                if ui.interact(hit.expand(4.0), ui.id().with("login"), Sense::click()).clicked() {
                    *pending = Some(Pending::Login);
                }
                if *login {
                    p.rect_filled(box_r, 3.5, pal.accent);
                    let c = box_r.center();
                    let pts = vec![c + Vec2::new(-3.5, 0.2), c + Vec2::new(-1.0, 2.8), c + Vec2::new(3.6, -2.6)];
                    p.add(egui::Shape::line(pts, Stroke::new(1.8, Color32::WHITE)));
                } else {
                    p.rect(box_r, 3.5, pal.control, Stroke::new(1.0, pal.border), StrokeKind::Inside);
                }
                p.text(Pos2::new(field_x + 22.0, y + row_h / 2.0), Align2::LEFT_CENTER, login_text, body.clone(), pal.text);

                // 快捷键
                y += row_h + 14.0;
                label(y, RECORDER.y, "快捷键");
                let rec_x = right - RECORDER.x;
                *hover_recorder = None;
                for (i, a) in Action::ALL.into_iter().enumerate() {
                    let ry = y + i as f32 * (RECORDER.y + 8.0);
                    p.text(Pos2::new(field_x, ry + RECORDER.y / 2.0), Align2::LEFT_CENTER, a.title(), body.clone(), pal.text);
                    let r = Rect::from_min_size(Pos2::new(rec_x, ry), RECORDER);
                    let resp = ui.interact(r, ui.id().with(("rec", i)), Sense::click());
                    let rec = *recording == Some(a);
                    let key = a.key();
                    let clear = Rect::from_min_max(Pos2::new(r.max.x - 24.0, r.min.y), r.max);
                    if resp.hovered() {
                        *hover_recorder = Some(a);
                    }
                    if resp.clicked() {
                        let on_clear = resp.interact_pointer_pos().is_some_and(|q| clear.contains(q));
                        *pending = Some(if rec {
                            Pending::Stop
                        } else if key.is_some() && on_clear {
                            Pending::Clear(a)
                        } else {
                            Pending::Record(a)
                        });
                    }
                    if rec {
                        p.rect(r.shrink(0.5), 6, pal.accent.gamma_multiply(0.12), Stroke::new(1.5, pal.accent), StrokeKind::Middle);
                    } else {
                        p.rect(r.shrink(0.5), 6, pal.control, Stroke::new(1.0, pal.border), StrokeKind::Middle);
                    }
                    let (text, color, font) = if rec {
                        let m = hotkeys::modifier_symbols(*live_mods);
                        (if m.is_empty() { "请按下快捷键".to_string() } else { format!("{m}…") }, pal.accent, body.clone())
                    } else if let Some(k) = key {
                        (k.display(), pal.text, crate::fonts::medium(13.0))
                    } else {
                        ("点击设置".to_string(), pal.tertiary, body.clone())
                    };
                    p.text(r.center(), Align2::CENTER_CENTER, text, font, color);
                    if !rec && key.is_some() && resp.hovered() {
                        crate::icons::draw(&p, "xmark.circle.fill", 12.0, clear.center(), pal.tertiary);
                        if resp.hover_pos().is_some_and(|q| clear.contains(q)) {
                            ctx.set_cursor_icon(CursorIcon::PointingHand);
                        }
                    }
                }
                y += 4.0 * RECORDER.y + 3.0 * 8.0 + 10.0;
                if let Some(m) = message.as_ref() {
                    let galley = ui.fonts_mut(|f| {
                        f.layout(m.clone(), crate::fonts::regular(12.0), pal.red, right - field_x)
                    });
                    let h = galley.size().y;
                    p.galley(Pos2::new(field_x, y), galley, pal.red);
                    y += h + 10.0;
                }
                let small = crate::fonts::regular(11.0);
                let reset_text = "恢复默认快捷键";
                let rw = text_w(reset_text, &small) + 20.0;
                if button(ui, Rect::from_min_size(Pos2::new(field_x, y), Vec2::new(rw, 19.0)), reset_text, small) {
                    *pending = Some(Pending::Reset);
                }
                y += 19.0;
                content_bottom = y + 22.0;
            });
        });
        if (content_bottom - *height).abs() > 0.5 && content_bottom > 0.0 {
            *height = content_bottom;
            // macOS 改大小时保持左下角不动，改完把上边放回原处
            let pos = host.window.outer_position().ok();
            let _ = host.window.request_inner_size(LogicalSize::new(WIDTH as f64, content_bottom as f64));
            if let Some(pos) = pos {
                host.window.set_outer_position(pos);
            }
        }
    }
}
