//! 连续截图：区域选好后保持不变，每按一次快捷键截一张。
//! 截到的图先留在内存里。结束时选“拼长图”或“逐张保存”，各自打开一个窗口再保存。

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowId};

use crate::annot::ACCENT;
use crate::capture::{Image, MonitorInfo, RegionCapturer, SendImage};
use crate::gfx::{Gpu, Host};
use crate::hotkeys::Action;

const INSET: f64 = 3.0;
const FLASH: Duration = Duration::from_millis(180);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HudItem {
    Shoot,
    Reselect,
    End(EndMode),
}

/// 结束连续截图后怎么处理截到的图
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EndMode {
    Stitch,
    Separate,
}

impl EndMode {
    fn title(self) -> &'static str {
        match self {
            EndMode::Stitch => "拼长图",
            EndMode::Separate => "逐张保存",
        }
    }
}

pub struct Session {
    /// 区域，全局坐标（点）
    pub region: [f64; 4],
    pub monitor: MonitorInfo,
    border: Host,
    hud: Host,
    hud_items: Vec<(HudItem, Rect)>,
    hud_label: Rect,
    hover: Option<HudItem>,
    capturer: Option<RegionCapturer>,
    pub count: usize,
    pub shots: BTreeMap<usize, Image>,
    pub pending: usize,
    flash_until: Option<Instant>,
    pub hidden: bool,
    /// 已经结束，等还没返回的截图；结束后打开哪个窗口
    pub ending: Option<EndMode>,
}

fn make_window(el: &ActiveEventLoop, title: &str, frame: [f64; 4]) -> Result<Arc<Window>, String> {
    let attrs = Window::default_attributes()
        .with_title(title)
        .with_decorations(false)
        .with_resizable(false)
        .with_visible(false)
        .with_transparent(true)
        .with_position(LogicalPosition::new(frame[0], frame[1]))
        .with_inner_size(LogicalSize::new(frame[2], frame[3]));
    Ok(Arc::new(el.create_window(attrs).map_err(|e| e.to_string())?))
}

fn gray(v: f32, a: f32) -> Color32 {
    let g = (v * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(g, g, g, (a * 255.0).round() as u8)
}

fn shoot_title() -> String {
    match Action::Shoot.key() {
        Some(k) => format!("截一张  {}", k.display()),
        None => "截一张".into(),
    }
}

impl Session {
    pub fn new(el: &ActiveEventLoop, gpu: &Gpu, region: [f64; 4], monitor: MonitorInfo) -> Result<Session, String> {
        let border_win = make_window(el, "连续截图区域", [0.0, 0.0, 10.0, 10.0])?;
        crate::platform::configure(&border_win, crate::platform::Style::Border);
        let hud_win = make_window(el, "连续截图", [0.0, 0.0, 300.0, 40.0])?;
        crate::platform::configure(&hud_win, crate::platform::Style::Hud);
        crate::platform::prevent_activation(&hud_win);
        let mut s = Session {
            region,
            monitor,
            border: Host::new(gpu, border_win, None),
            hud: Host::new(gpu, hud_win, None),
            hud_items: vec![],
            hud_label: Rect::NOTHING,
            hover: None,
            capturer: None,
            count: 0,
            shots: BTreeMap::new(),
            pending: 0,
            flash_until: None,
            hidden: true,
            ending: None,
        };
        s.show(gpu);
        Ok(s)
    }

    pub fn owns(&self, id: WindowId) -> bool {
        self.border.id() == id || self.hud.id() == id
    }

    /// 换一个区域继续截，已经截到的图保留
    pub fn set_region(&mut self, region: [f64; 4], monitor: MonitorInfo) {
        self.region = region;
        self.monitor = monitor;
        self.capturer = None;
    }

    pub fn show(&mut self, gpu: &Gpu) {
        let r = self.region;
        let f = [r[0] - INSET, r[1] - INSET, r[2] + INSET * 2.0, r[3] + INSET * 2.0];
        // 先改大小再定位置：macOS 改大小时保持左下角不动
        let _ = self.border.window.request_inner_size(LogicalSize::new(f[2], f[3]));
        self.border.window.set_outer_position(LogicalPosition::new(f[0], f[1]));
        self.layout_hud();
        self.place_hud();
        self.border.reveal_after_paint(false, true);
        self.hud.reveal_after_paint(false, false);
        self.hidden = false;
        self.paint_border(gpu);
        self.paint_hud(gpu);
        if self.capturer.is_none() {
            let m = &self.monitor;
            let local = [r[0] - m.frame[0], r[1] - m.frame[1], r[2], r[3]];
            #[cfg(target_os = "macos")]
            let c = RegionCapturer::new(m.id, local, m.scale);
            #[cfg(not(target_os = "macos"))]
            let c = RegionCapturer::new(m.x, m.y, local, m.scale);
            match c {
                Ok(c) => self.capturer = Some(c),
                Err(e) => crate::log::write(&format!("准备连续截图失败：{e}")),
            }
        }
    }

    pub fn hide(&mut self, gpu: &Gpu) {
        self.hidden = true;
        self.border.paint(gpu, true, |_| {});
        self.hud.paint(gpu, true, |_| {});
        crate::platform::park(&self.border.window);
        crate::platform::park(&self.hud.window);
    }

    /// 截一张。`done` 在截图完成后（其他线程上）调用。
    pub fn shoot(&mut self, gpu: &Gpu, done: impl FnOnce(usize, Result<SendImage, String>) + Send + 'static) -> bool {
        let Some(c) = &self.capturer else { return false };
        self.count += 1;
        self.pending += 1;
        let index = self.count;
        c.capture(move |r| done(index, r));
        self.flash_until = Some(Instant::now() + FLASH);
        let right = self.hud_right();
        self.layout_hud();
        if let Some(r) = right {
            self.place_hud_keep_right(r);
        }
        self.paint_border(gpu);
        self.paint_hud(gpu);
        true
    }

    pub fn shot_done(&mut self, index: usize, img: Option<Image>) {
        self.pending = self.pending.saturating_sub(1);
        if let Some(img) = img {
            self.shots.insert(index, img);
        }
    }

    /// 返回下一次需要处理的时间
    pub fn tick(&mut self, gpu: &Gpu) -> Option<Instant> {
        if let Some(t) = self.flash_until {
            if Instant::now() >= t {
                self.flash_until = None;
                self.paint_border(gpu);
            } else {
                return Some(t);
            }
        }
        [self.border.repaint_at, self.hud.repaint_at].into_iter().flatten().min()
    }

    pub fn redraw_due(&mut self, now: Instant) {
        for h in [&mut self.border, &mut self.hud] {
            if h.repaint_at.is_some_and(|r| r <= now) {
                h.repaint_at = None;
                h.window.request_redraw();
            }
        }
    }

    pub fn window_event(&mut self, gpu: &Gpu, id: WindowId, event: &WindowEvent) -> Option<HudItem> {
        if self.border.id() == id {
            self.border.on_event(gpu, event);
            if matches!(event, WindowEvent::RedrawRequested) && !self.hidden {
                self.paint_border(gpu);
            }
            return None;
        }
        self.hud.on_event(gpu, event);
        match event {
            WindowEvent::RedrawRequested if !self.hidden => self.paint_hud(gpu),
            WindowEvent::CursorMoved { position, .. } => {
                let p = position.to_logical::<f32>(self.hud.window.scale_factor());
                let h = self.item_at(Pos2::new(p.x, p.y));
                if h != self.hover {
                    self.hover = h;
                    self.hud.window.request_redraw();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.hover = None;
                self.hud.window.request_redraw();
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                match self.hover {
                    Some(item) => return Some(item),
                    None => {
                        let _ = self.hud.window.drag_window();
                    }
                }
            }
            _ => {}
        }
        None
    }

    fn item_at(&self, p: Pos2) -> Option<HudItem> {
        self.hud_items.iter().find(|(_, r)| r.contains(p)).map(|(i, _)| *i)
    }

    fn layout_hud(&mut self) {
        let h = 40.0;
        let ctx = self.hud.ctx.clone();
        let width = |t: &str, f: egui::FontId| ctx.fonts_mut(|fs| fs.layout_no_wrap(t.into(), f, Color32::WHITE).size().x);
        let mut x = 14.0;
        let lw = width("已截 000 张", crate::fonts::medium(12.5)).ceil();
        self.hud_label = Rect::from_min_size(Pos2::new(x, 0.0), Vec2::new(lw, h));
        x += lw + 8.0;
        let sw = width(&shoot_title(), crate::fonts::semibold(12.5)).ceil() + 24.0;
        self.hud_items = vec![(HudItem::Shoot, Rect::from_min_size(Pos2::new(x, 6.0), Vec2::new(sw, h - 12.0)))];
        x += sw + 4.0;
        self.hud_items.push((HudItem::Reselect, Rect::from_min_size(Pos2::new(x, 5.0), Vec2::new(32.0, h - 10.0))));
        x += 32.0 + 4.0;
        for mode in [EndMode::Stitch, EndMode::Separate] {
            let w = width(mode.title(), crate::fonts::medium(12.5)).ceil() + 20.0;
            self.hud_items.push((HudItem::End(mode), Rect::from_min_size(Pos2::new(x, 6.0), Vec2::new(w, h - 12.0))));
            x += w + 4.0;
        }
        x -= 4.0;
        let size = LogicalSize::new((x + 6.0) as f64, h as f64);
        let _ = self.hud.window.request_inner_size(size);
        // 悬停说明用系统的提示框，控制条很小，画不下
        let tips: Vec<([f64; 4], String)> = self
            .hud_items
            .iter()
            .map(|(item, r)| {
                let text = match item {
                    HudItem::Shoot => "截取当前区域".to_string(),
                    HudItem::Reselect => "重新选择区域".to_string(),
                    HudItem::End(EndMode::Stitch) => match Action::Continuous.key() {
                        Some(k) => format!("结束并拼成一张长图（{}）", k.display()),
                        None => "结束并拼成一张长图".to_string(),
                    },
                    HudItem::End(EndMode::Separate) => "结束并逐张挑选保存".to_string(),
                };
                ([r.min.x as f64, r.min.y as f64, r.width() as f64, r.height() as f64], text)
            })
            .collect();
        crate::platform::set_tooltips(&self.hud.window, &tips);
    }

    fn hud_size(&self) -> (f64, f64) {
        let last = self.hud_items.last().map(|(_, r)| r.max.x).unwrap_or(200.0);
        ((last + 6.0) as f64, 40.0)
    }

    /// 控制条放在区域右下方；放不下时放到上方，再放不下放进区域里
    fn place_hud(&mut self) {
        let (w, h) = self.hud_size();
        let r = self.region;
        let vf = crate::platform::visible_frame(self.monitor.id).unwrap_or(self.monitor.frame);
        let mut x = r[0] + r[2] - w;
        x = x.max(vf[0] + 6.0).min(vf[0] + vf[2] - w - 6.0);
        let mut y = r[1] + r[3] + 10.0;
        if y + h > vf[1] + vf[3] - 6.0 {
            y = r[1] - 10.0 - h;
            if y < vf[1] + 6.0 {
                y = r[1] + r[3] - 10.0 - h;
            }
        }
        self.hud.window.set_outer_position(LogicalPosition::new(x, y));
    }

    /// 控制条右边缘的位置（控制条可能被拖动过）
    fn hud_right(&self) -> Option<f64> {
        let scale = self.hud.window.scale_factor();
        let pos = self.hud.window.outer_position().ok()?.to_logical::<f64>(scale);
        Some(pos.x + self.hud.window.inner_size().to_logical::<f64>(scale).width)
    }

    /// 宽度变化时保持右边缘不动
    fn place_hud_keep_right(&mut self, right: f64) {
        let scale = self.hud.window.scale_factor();
        let Ok(pos) = self.hud.window.outer_position() else { return };
        let pos = pos.to_logical::<f64>(scale);
        let (w, _) = self.hud_size();
        self.hud.window.set_outer_position(LogicalPosition::new(right - w, pos.y));
    }

    fn paint_border(&mut self, gpu: &Gpu) {
        let flashing = self.flash_until.is_some();
        self.border.paint(gpu, false, |ctx| {
            let p = ctx.layer_painter(egui::LayerId::background());
            // 边框画在选区外侧，不会进入截图
            let r = ctx.content_rect().shrink(INSET as f32 / 2.0);
            let w = INSET as f32;
            if flashing {
                p.rect_stroke(r, 0, Stroke::new(w, Color32::WHITE), StrokeKind::Middle);
            } else {
                p.rect_stroke(r, 0, Stroke::new(w, Color32::from_black_alpha(89)), StrokeKind::Middle);
                let pts = vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
                for s in Shape::dashed_line(&pts, Stroke::new(w, ACCENT), 6.0, 4.0) {
                    p.add(s);
                }
            }
        });
    }

    fn paint_hud(&mut self, gpu: &Gpu) {
        let count = self.count;
        let items = self.hud_items.clone();
        let label = self.hud_label;
        let hover = self.hover;
        self.hud.paint(gpu, false, |ctx| {
            let p = ctx.layer_painter(egui::LayerId::background());
            let b = ctx.content_rect();
            p.rect(b.shrink(0.5), 10, gray(0.11, 0.96), Stroke::new(1.0, gray(1.0, 0.12)), StrokeKind::Middle);
            p.text(
                Pos2::new(label.min.x, label.center().y),
                Align2::LEFT_CENTER,
                format!("已截 {count} 张"),
                crate::fonts::medium(12.5),
                gray(0.92, 1.0),
            );
            for (item, r) in &items {
                match item {
                    HudItem::Shoot => {
                        let fill =
                            if hover == Some(*item) { ACCENT.lerp_to_gamma(Color32::WHITE, 0.15) } else { ACCENT };
                        p.rect_filled(*r, 6, fill);
                        p.text(r.center(), Align2::CENTER_CENTER, shoot_title(), crate::fonts::semibold(12.5), Color32::WHITE);
                    }
                    HudItem::Reselect => {
                        if hover == Some(*item) {
                            p.rect_filled(r.shrink2(Vec2::new(2.0, 0.0)), 6, gray(1.0, 0.1));
                        }
                        crate::icons::draw(&p, "viewfinder", 14.0, r.center(), gray(0.92, 1.0));
                    }
                    HudItem::End(mode) => {
                        let a = if hover == Some(*item) { 0.2 } else { 0.12 };
                        p.rect_filled(*r, 6, gray(1.0, a));
                        p.text(r.center(), Align2::CENTER_CENTER, mode.title(), crate::fonts::medium(12.5), gray(0.95, 1.0));
                    }
                }
            }
        });
    }
}
