//! 钉在桌面上的截图：可拖动、缩放，双击或 Esc 关闭

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Color32, Pos2, Rect, Stroke, StrokeKind};
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::Window;

use crate::capture::Image;
use crate::gfx::{Gpu, Host};

pub enum PinAction {
    Close,
    Copy,
    Save,
}

pub struct Pin {
    pub id: u32,
    pub host: Host,
    pub image: Image,
    _texture: wgpu::Texture,
    tex_id: egui::TextureId,
    /// 窗口位置和大小（全局坐标，点）
    frame: [f64; 4],
    base: [f64; 2],
    zoom: f64,
    mods: ModifiersState,
    last_press: Option<Instant>,
}

impl Pin {
    pub fn new(el: &ActiveEventLoop, gpu: &Gpu, id: u32, image: Image, frame: [f64; 4]) -> Result<Pin, String> {
        let attrs = Window::default_attributes()
            .with_title("钉图")
            .with_decorations(false)
            .with_resizable(false)
            .with_visible(false)
            .with_transparent(true)
            .with_position(LogicalPosition::new(frame[0], frame[1]))
            .with_inner_size(LogicalSize::new(frame[2], frame[3]));
        let window = Arc::new(el.create_window(attrs).map_err(|e| e.to_string())?);
        crate::platform::configure(&window, crate::platform::Style::Pin);
        let mut host = Host::new(gpu, window, None);
        #[cfg(target_os = "macos")]
        host.set_color_space(image.cs.clone());
        let texture = gpu.upload_texture("pin", image.width, image.height, false, &image.rgba, image.width * 4);
        let tex_id = host.register_texture(gpu, &texture, false);
        host.reveal_after_paint(true, false);
        let mut pin = Pin {
            id,
            host,
            image,
            _texture: texture,
            tex_id,
            frame,
            base: [frame[2], frame[3]],
            zoom: 1.0,
            mods: ModifiersState::empty(),
            last_press: None,
        };
        pin.paint(gpu);
        Ok(pin)
    }

    pub fn paint(&mut self, gpu: &Gpu) {
        let tex = self.tex_id;
        self.host.paint(gpu, false, |ctx| {
            let p = ctx.layer_painter(egui::LayerId::background());
            let r = ctx.content_rect();
            p.image(tex, r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            p.rect_stroke(r, 0, Stroke::new(1.0, Color32::from_rgba_unmultiplied(128, 128, 128, 128)), StrokeKind::Inside);
        });
    }

    pub fn window_event(&mut self, gpu: &Gpu, event: &WindowEvent) -> Option<PinAction> {
        self.host.on_event(gpu, event);
        match event {
            WindowEvent::RedrawRequested => self.paint(gpu),
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                let now = Instant::now();
                if self.last_press.is_some_and(|t| now.duration_since(t) < Duration::from_millis(500)) {
                    return Some(PinAction::Close);
                }
                self.last_press = Some(now);
                let _ = self.host.window.drag_window();
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Right, .. } => {
                self.context_menu();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let d = match delta {
                    MouseScrollDelta::PixelDelta(p) => p.y / self.host.window.scale_factor() * 0.01,
                    MouseScrollDelta::LineDelta(_, y) => *y as f64 * 0.06,
                };
                self.set_zoom(self.zoom * (1.0 + d), None);
            }
            WindowEvent::PinchGesture { delta, .. } => self.set_zoom(self.zoom * (1.0 + delta), None),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let cmd = self.mods.super_key();
                match (&event.logical_key, cmd) {
                    (Key::Named(NamedKey::Escape), _) => return Some(PinAction::Close),
                    (Key::Character(c), true) if c.eq_ignore_ascii_case("w") => return Some(PinAction::Close),
                    (Key::Character(c), true) if c.eq_ignore_ascii_case("c") => return Some(PinAction::Copy),
                    (Key::Character(c), true) if c.eq_ignore_ascii_case("s") => return Some(PinAction::Save),
                    _ => {}
                }
            }
            _ => {}
        }
        None
    }

    /// 按比例缩放，`anchor` 是缩放中心（全局坐标）；默认用鼠标位置
    pub fn set_zoom(&mut self, z: f64, anchor: Option<(f64, f64)>) {
        let nz = z.clamp(0.1, 8.0);
        // 窗口可能被拖动过，先取实际位置
        let scale = self.host.window.scale_factor();
        if let Ok(p) = self.host.window.outer_position() {
            let p = p.to_logical::<f64>(scale);
            self.frame[0] = p.x;
            self.frame[1] = p.y;
        }
        let old = self.frame;
        let anchor = anchor.unwrap_or_else(crate::platform::mouse_location);
        let aspect = self.base[0] / self.base[1].max(1.0);
        let (w, h) = (self.base[0] * nz, self.base[0] * nz / aspect);
        let fx = (anchor.0 - old[0]) / old[2];
        let fy = (anchor.1 - old[1]) / old[3];
        let (x, y) = ((anchor.0 - w * fx).round(), (anchor.1 - h * fy).round());
        self.zoom = nz;
        self.frame = [x, y, w.round(), h.round()];
        // 先改大小再定位置：macOS 改大小时保持左下角不动
        let _ = self.host.window.request_inner_size(LogicalSize::new(w.round(), h.round()));
        self.host.window.set_outer_position(LogicalPosition::new(x, y));
        self.host.window.request_redraw();
    }

    pub fn reset_zoom(&mut self) {
        let c = (self.frame[0] + self.frame[2] / 2.0, self.frame[1] + self.frame[3] / 2.0);
        self.set_zoom(1.0, Some(c));
    }

    fn context_menu(&self) {
        #[cfg(target_os = "macos")]
        {
            use tray_icon::menu::accelerator::{Accelerator, Code, Modifiers};
            use tray_icon::menu::{ContextMenu, Menu, MenuItem, PredefinedMenuItem};
            use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let id = |s: &str| format!("pin:{}:{s}", self.id);
            let acc = |c| Some(Accelerator::new(Modifiers::META, c));
            let menu = Menu::new();
            let _ = menu.append_items(&[
                &MenuItem::with_id(id("copy"), "复制", true, acc(Code::KeyC)),
                &MenuItem::with_id(id("save"), "保存到截图文件夹", true, acc(Code::KeyS)),
                &MenuItem::with_id(id("reset"), "原始大小", true, None),
                &PredefinedMenuItem::separator(),
                &MenuItem::with_id(id("close"), "关闭", true, acc(Code::KeyW)),
            ]);
            let Ok(handle) = self.host.window.window_handle() else { return };
            let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
            unsafe { menu.show_context_menu_for_nsview(h.ns_view.as_ptr(), None) };
        }
    }
}

/// 菜单项编号形如“pin:3:copy”，拆成钉图编号和动作
pub fn parse_menu_id(id: &str) -> Option<(u32, &str)> {
    let rest = id.strip_prefix("pin:")?;
    let (n, action) = rest.split_once(':')?;
    Some((n.parse().ok()?, action))
}
