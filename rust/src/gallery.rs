//! 逐张保存窗口：上方查看大图，下方缩略图一字排开，点缩略图切换。删掉不要的图后一起保存。

use std::sync::Arc;

use egui::{Align2, Color32, CursorIcon, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::annot::ACCENT;
use crate::capture::{Image, MonitorInfo};
use crate::finish::{BUTTON_H, FinishAction, Frame, button, button_width, confirm_discard, gray};
use crate::gfx::{Gpu, Host};

const BAR: f32 = 60.0;
const STRIP: f32 = 96.0;
const THUMB_H: f32 = 64.0;
const THUMB_GAP: f32 = 10.0;
const PAD: f32 = 16.0;

#[derive(Clone, Copy)]
enum Pending {
    Save,
    Undo,
    Remove(usize),
}

pub struct Gallery {
    pub host: Host,
    frames: Vec<Frame>,
    removed: Vec<(usize, Frame)>,
    current: usize,
    /// 选中项变了，下一帧把它滚进视野
    reveal: bool,
    pending: Option<Pending>,
}

impl Gallery {
    pub fn new(el: &ActiveEventLoop, gpu: &Gpu, images: Vec<Image>, monitor: &MonitorInfo) -> Result<Gallery, String> {
        let scale = monitor.scale as f32;
        let first = &images[0];
        let vf = crate::platform::visible_frame(monitor.id).unwrap_or(monitor.frame);
        // 大图区按第一张的比例，不超过原始尺寸，也不超过屏幕可用区域
        let aspect = first.height as f32 / first.width.max(1) as f32;
        let max_view_h = vf[3] as f32 * 0.85 - BAR - STRIP - PAD * 2.0;
        let mut view_w = (first.width as f32 / scale).clamp(520.0, 960.0);
        if view_w * aspect > max_view_h {
            view_w = (max_view_h / aspect).max(520.0);
        }
        let view_h = (view_w * aspect).min(max_view_h).max(240.0);

        let attrs = Window::default_attributes()
            .with_title("逐张保存")
            .with_visible(false)
            .with_theme(Some(winit::window::Theme::Dark))
            .with_min_inner_size(LogicalSize::new(520.0, 420.0))
            .with_inner_size(LogicalSize::new(400.0, 300.0));
        let window = Arc::new(el.create_window(attrs).map_err(|e| e.to_string())?);
        let mut host = Host::new(gpu, window, None);
        #[cfg(target_os = "macos")]
        host.set_color_space(first.cs.clone());
        let frames: Vec<Frame> = images.into_iter().map(|img| Frame::new(gpu, &mut host, img)).collect();

        let size = [(view_w + PAD * 2.0) as f64, (view_h + PAD * 2.0 + STRIP + BAR) as f64];
        // 先改大小再定位置：macOS 改大小时保持左下角不动
        let _ = host.window.request_inner_size(LogicalSize::new(size[0], size[1]));
        host.window.set_outer_position(LogicalPosition::new(
            vf[0] + (vf[2] - size[0]) / 2.0,
            (vf[1] + (vf[3] - size[1]) / 2.0 - 30.0).max(vf[1]),
        ));
        host.ctx.set_visuals(egui::Visuals::dark());
        host.reveal_after_paint(true, false);
        host.window.request_redraw();
        Ok(Gallery { host, frames, removed: vec![], current: 0, reveal: false, pending: None })
    }

    pub fn debug_save(&mut self) {
        self.pending = Some(Pending::Save);
    }

    pub fn window_event(&mut self, gpu: &Gpu, event: &WindowEvent) -> Option<FinishAction> {
        self.host.on_event(gpu, event);
        match event {
            WindowEvent::RedrawRequested => {
                self.paint(gpu);
                return self.run_pending();
            }
            WindowEvent::CloseRequested => {
                if confirm_discard(&self.host.window, self.frames.len()) {
                    return Some(FinishAction::Closed);
                }
            }
            _ => {}
        }
        None
    }

    fn run_pending(&mut self) -> Option<FinishAction> {
        let p = self.pending.take()?;
        self.host.window.request_redraw();
        match p {
            Pending::Undo => {
                if let Some((i, f)) = self.removed.pop() {
                    let i = i.min(self.frames.len());
                    self.frames.insert(i, f);
                    self.current = i;
                    self.reveal = true;
                }
                None
            }
            Pending::Remove(i) => {
                if self.frames.len() > 1 && i < self.frames.len() {
                    let f = self.frames.remove(i);
                    self.removed.push((i, f));
                    if self.current > i || self.current >= self.frames.len() {
                        self.current = self.current.saturating_sub(1);
                    }
                    self.reveal = true;
                }
                None
            }
            Pending::Save => {
                let n = self.frames.len();
                if n == 1 {
                    crate::output::save_to_folder(&self.frames[0].image);
                    return Some(FinishAction::Saved("已保存到截图文件夹".into()));
                }
                let folder = crate::prefs::save_folder().join(format!("连续截图 {}", crate::output::stamp()));
                let _ = std::fs::create_dir_all(&folder);
                for (i, f) in self.frames.iter().enumerate() {
                    crate::output::write(&f.image, &folder.join(format!("{:03}.png", i + 1)));
                }
                Some(FinishAction::Saved(format!("已保存 {n} 张截图")))
            }
        }
    }

    fn paint(&mut self, gpu: &Gpu) {
        let Gallery { host, frames, current, reveal, pending, .. } = self;
        host.paint(gpu, false, |ctx| {
            let n = frames.len();
            let can_remove = n > 1;
            ctx.input(|i| {
                if i.modifiers.command && i.key_pressed(egui::Key::Z) {
                    *pending = Some(Pending::Undo);
                } else if i.key_pressed(egui::Key::ArrowLeft) && *current > 0 {
                    *current -= 1;
                    *reveal = true;
                } else if i.key_pressed(egui::Key::ArrowRight) && *current + 1 < n {
                    *current += 1;
                    *reveal = true;
                } else if can_remove && (i.key_pressed(egui::Key::Backspace) || i.key_pressed(egui::Key::Delete)) {
                    *pending = Some(Pending::Remove(*current));
                } else if i.key_pressed(egui::Key::Enter) {
                    *pending = Some(Pending::Save);
                }
            });
            ctx.root_ui(|root| {
                egui::Panel::bottom("bar")
                    .exact_size(BAR)
                    .frame(egui::Frame::NONE.fill(gray(0.12, 1.0)))
                    .show_separator_line(false)
                    .show(root, |ui| {
                        let r = ui.max_rect();
                        ui.painter().hline(r.x_range(), r.top() + 0.5, Stroke::new(1.0, gray(1.0, 0.1)));
                        let y = r.center().y - BUTTON_H / 2.0;
                        ui.painter().text(
                            Pos2::new(r.left() + PAD, r.center().y),
                            Align2::LEFT_CENTER,
                            format!("{} / {}", *current + 1, n),
                            crate::fonts::medium(13.0),
                            gray(1.0, 0.6),
                        );
                        let save_text = format!("保存 {n} 张");
                        let ws = button_width(ui, &save_text);
                        let x_save = r.right() - PAD - ws;
                        let wd = button_width(ui, "删除这张");
                        let (_, del) = button(ui, x_save - 10.0 - wd, y, "删除这张", false, can_remove);
                        let (_, save) = button(ui, x_save, y, &save_text, true, true);
                        if del {
                            *pending = Some(Pending::Remove(*current));
                        }
                        if save {
                            *pending = Some(Pending::Save);
                        }
                    });
                egui::Panel::bottom("strip")
                    .exact_size(STRIP)
                    .frame(egui::Frame::NONE.fill(gray(0.09, 1.0)))
                    .show_separator_line(false)
                    .show(root, |ui| {
                        let strip = ui.max_rect();
                        ui.painter().hline(strip.x_range(), strip.top() + 0.5, Stroke::new(1.0, gray(1.0, 0.08)));
                        egui::ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
                            let widths: Vec<f32> = frames
                                .iter()
                                .map(|f| (THUMB_H * f.image.width as f32 / f.image.height.max(1) as f32).round())
                                .collect();
                            let total = widths.iter().sum::<f32>() + THUMB_GAP * (n.saturating_sub(1)) as f32 + PAD * 2.0;
                            let avail = ui.available_width();
                            let (outer, _) = ui.allocate_exact_size(Vec2::new(total.max(avail), STRIP), Sense::hover());
                            // 缩略图少时居中
                            let mut x = outer.min.x + ((avail - total).max(0.0) / 2.0).round() + PAD;
                            let y = outer.center().y - THUMB_H / 2.0;
                            let painter = ui.painter_at(outer);
                            for (i, f) in frames.iter().enumerate() {
                                let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(widths[i], THUMB_H));
                                x += widths[i] + THUMB_GAP;
                                let resp = ui.interact(r, ui.id().with(("thumb", i)), Sense::click());
                                let selected = i == *current;
                                painter.image(f.tex, r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                                if !selected {
                                    painter.rect_filled(r, 0, Color32::from_black_alpha(if resp.hovered() { 40 } else { 110 }));
                                }
                                let stroke = if selected { Stroke::new(2.0, ACCENT) } else { Stroke::new(1.0, gray(1.0, 0.15)) };
                                painter.rect_stroke(r.expand(if selected { 2.0 } else { 0.5 }), 3, stroke, StrokeKind::Middle);

                                let x_rect = Rect::from_center_size(r.right_top() + Vec2::new(-10.0, 10.0), Vec2::splat(16.0));
                                let on_x = can_remove && resp.hover_pos().is_some_and(|p| x_rect.contains(p));
                                if can_remove && resp.hovered() {
                                    painter.circle_filled(x_rect.center(), 8.0, gray(if on_x { 0.3 } else { 0.08 }, 0.9));
                                    crate::icons::draw(&painter, "xmark", 8.0, x_rect.center(), Color32::WHITE);
                                }
                                if resp.hovered() {
                                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                                }
                                if resp.clicked() {
                                    if on_x {
                                        *pending = Some(Pending::Remove(i));
                                    } else {
                                        *current = i;
                                    }
                                }
                                if selected && *reveal {
                                    ui.scroll_to_rect(r.expand(PAD), None);
                                    *reveal = false;
                                }
                            }
                        });
                    });
                egui::CentralPanel::default().frame(egui::Frame::NONE.fill(gray(0.12, 1.0))).show(root, |ui| {
                    let area = ui.max_rect().shrink(PAD);
                    let Some(f) = frames.get(*current) else { return };
                    let scale = ctx.pixels_per_point();
                    // 按比例放进大图区，不放大到超过原始像素
                    let iw = f.image.width as f32 / scale.max(1.0);
                    let ih = f.image.height as f32 / scale.max(1.0);
                    let s = (area.width() / iw).min(area.height() / ih).min(1.0);
                    let size = Vec2::new((iw * s).round(), (ih * s).round());
                    let r = Rect::from_center_size(area.center(), size);
                    let r = egui::emath::GuiRounding::round_to_pixels(r, scale);
                    ui.painter().image(f.tex, r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                    ui.painter().rect_stroke(r, 0, Stroke::new(1.0, gray(1.0, 0.1)), StrokeKind::Outside);
                });
            });
        });
    }
}
