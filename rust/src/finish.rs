//! 连续截图结束后的两个窗口：拼长图（本文件）和逐张保存（gallery.rs）。
//! 拼长图窗口预览拼接结果，可以删掉不要的图；打开台词模式后只保留每张的字幕区，字幕区可以拖动调整。

use std::sync::Arc;

use egui::{Align2, Color32, CursorIcon, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::annot::ACCENT;
use crate::capture::{Image, MonitorInfo};
use crate::gfx::{Gpu, Host};
use crate::stitch::{self, SubtitleBand};

const BAR: f32 = 60.0;
/// 底栏的按钮全部放得下的宽度
const MIN_WIDTH: f64 = 520.0;

pub enum FinishAction {
    Toast(String),
    /// 已保存，显示提示并关掉窗口
    Saved(String),
    /// 放弃，窗口可以关掉了
    Closed,
}

/// 连续截图结束后打开的窗口
pub enum View {
    Stitch(Finish),
    Gallery(crate::gallery::Gallery),
}

impl View {
    pub fn host(&self) -> &Host {
        match self {
            View::Stitch(f) => &f.host,
            View::Gallery(g) => &g.host,
        }
    }

    pub fn host_mut(&mut self) -> &mut Host {
        match self {
            View::Stitch(f) => &mut f.host,
            View::Gallery(g) => &mut g.host,
        }
    }

    pub fn window_event(&mut self, gpu: &Gpu, event: &WindowEvent) -> Option<FinishAction> {
        match self {
            View::Stitch(f) => f.window_event(gpu, event),
            View::Gallery(g) => g.window_event(gpu, event),
        }
    }

    /// 调试：模拟点保存
    pub fn debug_save(&mut self) {
        match self {
            View::Stitch(f) => f.pending = Some(Pending::Stitch),
            View::Gallery(g) => g.debug_save(),
        }
        self.host().window.request_redraw();
    }
}

const SUBTITLE_KEY: &str = "stitchSubtitleMode";

fn subtitle_mode_saved() -> bool {
    crate::prefs::numbers(SUBTITLE_KEY).is_some_and(|v| v.first().is_some_and(|x| *x > 0.5))
}

#[derive(Clone, Copy, PartialEq)]
enum DragKind {
    Top,
    Bottom,
    Move,
}

pub struct Frame {
    pub image: Image,
    _texture: wgpu::Texture,
    pub tex: egui::TextureId,
}

impl Frame {
    pub fn new(gpu: &Gpu, host: &mut Host, image: Image) -> Frame {
        let texture = gpu.upload_texture("frame", image.width, image.height, false, &image.rgba, image.width * 4);
        let tex = host.register_texture(gpu, &texture, false);
        Frame { image, _texture: texture, tex }
    }
}

pub fn gray(v: f32, a: f32) -> Color32 {
    let g = (v * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(g, g, g, (a * 255.0).round() as u8)
}

pub const BUTTON_H: f32 = 28.0;

pub fn button_width(ui: &egui::Ui, text: &str) -> f32 {
    let font = crate::fonts::medium(13.0);
    (ui.fonts_mut(|f| f.layout_no_wrap(text.into(), font, Color32::WHITE).size().x) + 28.0).ceil()
}

/// 底栏按钮，左上角在 (x, y)。返回宽度和是否被点击。
pub fn button(ui: &mut egui::Ui, x: f32, y: f32, text: &str, primary: bool, enabled: bool) -> (f32, bool) {
    let w = button_width(ui, text);
    let rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, BUTTON_H));
    let resp = ui.allocate_rect(rect, if enabled { Sense::click() } else { Sense::hover() });
    let hovered = enabled && resp.hovered();
    let fill = match (primary, hovered) {
        (true, false) => ACCENT,
        (true, true) => ACCENT.lerp_to_gamma(Color32::WHITE, 0.12),
        (false, false) => gray(1.0, 0.12),
        (false, true) => gray(1.0, 0.18),
    };
    let text_color = if enabled { Color32::WHITE } else { gray(1.0, 0.35) };
    ui.painter().rect_filled(rect, 6, if enabled { fill } else { gray(1.0, 0.06) });
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, crate::fonts::medium(13.0), text_color);
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    (w, enabled && resp.clicked())
}

/// 两段式切换，返回宽度和点击后的新值
fn segmented(ui: &mut egui::Ui, x: f32, y: f32, labels: [&str; 2], on: bool) -> (f32, Option<bool>) {
    let font = crate::fonts::medium(13.0);
    let ws: Vec<f32> = labels
        .iter()
        .map(|t| (ui.fonts_mut(|f| f.layout_no_wrap((*t).into(), font.clone(), Color32::WHITE).size().x) + 24.0).ceil())
        .collect();
    let total = ws[0] + ws[1] + 4.0;
    let outer = Rect::from_min_size(Pos2::new(x, y), Vec2::new(total, BUTTON_H));
    ui.painter().rect_filled(outer, 7, gray(1.0, 0.08));
    let mut clicked = None;
    let mut cx = x + 2.0;
    for (i, label) in labels.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(cx, y + 2.0), Vec2::new(ws[i], BUTTON_H - 4.0));
        let resp = ui.allocate_rect(r, Sense::click());
        let selected = (i == 1) == on;
        if selected {
            ui.painter().rect_filled(r, 5, gray(1.0, 0.2));
        } else if resp.hovered() {
            ui.painter().rect_filled(r, 5, gray(1.0, 0.08));
        }
        let color = if selected { Color32::WHITE } else { gray(1.0, 0.65) };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, *label, font.clone(), color);
        if resp.clicked() && !selected {
            clicked = Some(i == 1);
        }
        cx += ws[i];
    }
    (total, clicked)
}

pub fn confirm_discard(window: &Window, n: usize) -> bool {
    let r = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title(format!("放弃这 {n} 张截图吗？"))
        .set_description("关闭后这些截图不会保存。")
        .set_buttons(rfd::MessageButtons::OkCancelCustom("放弃".into(), "取消".into()))
        .set_parent(window)
        .show();
    matches!(r, rfd::MessageDialogResult::Custom(ref s) if s == "放弃") || matches!(r, rfd::MessageDialogResult::Ok)
}

pub struct Finish {
    pub host: Host,
    frames: Vec<Frame>,
    removed: Vec<(usize, Frame)>,
    band: SubtitleBand,
    /// 台词模式：只拼每张的字幕区
    subtitles: bool,
    /// 已经自动对准过。只在第一次进入台词模式时做，来回切换不会冲掉手动调整
    detected: bool,
    max_width: f32,
    drag: Option<(DragKind, f32, SubtitleBand)>,
    hover: Option<usize>,
    hover_remove: bool,
    pending: Option<Pending>,
}

#[derive(Clone, Copy)]
enum Pending {
    /// `manual` 表示用户点了“自动对准字幕”
    Detect { manual: bool },
    Stitch,
    Copy,
    Undo,
    Remove(usize),
}

/// 每张图在预览里的位置和取自原图的部分（像素，y 起点和高度），和拼出来的长图一致。
/// `whole_first` 为 true 时第一张显示整张图，拖动字幕框时才能看到框下面的画面。
fn layout(frames: &[Frame], band: Option<SubtitleBand>, whole_first: bool, width: f32) -> Vec<(Rect, f32, f32)> {
    let mut y = 0.0;
    frames
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let s = width / f.image.width as f32;
            let band = if whole_first && i == 0 { None } else { band };
            let (sy, sh) = stitch::source_rows(i, f.image.height, band);
            let (sy, sh) = (sy as f32, sh as f32);
            let r = Rect::from_min_size(Pos2::new(0.0, y), Vec2::new(width, sh * s));
            y += r.height();
            (r, sy, sh)
        })
        .collect()
}

impl Finish {
    pub fn new(el: &ActiveEventLoop, gpu: &Gpu, images: Vec<Image>, monitor: &MonitorInfo) -> Result<Finish, String> {
        let subtitles = subtitle_mode_saved();
        // 每组截图的字幕位置可能不同，进入台词模式时先识别，识别不到再用上次的位置
        let band = subtitles
            .then(|| stitch::detect_band(&images))
            .flatten()
            .or_else(SubtitleBand::saved)
            .unwrap_or(SubtitleBand::FALLBACK);
        let scale = monitor.scale as f32;
        let first = &images[0];
        let max_width = first.width as f32 / scale;
        let vf = crate::platform::visible_frame(monitor.id).unwrap_or(monitor.frame);
        let preview_width = max_width.clamp(360.0, 760.0);

        let window_title = "拼长图";
        let attrs = Window::default_attributes()
            .with_title(window_title)
            .with_visible(false)
            .with_theme(Some(winit::window::Theme::Dark))
            .with_min_inner_size(LogicalSize::new(MIN_WIDTH, 320.0))
            .with_inner_size(LogicalSize::new(400.0, 300.0));
        let window = Arc::new(el.create_window(attrs).map_err(|e| e.to_string())?);
        let mut host = Host::new(gpu, window, None);
        #[cfg(target_os = "macos")]
        host.set_color_space(first.cs.clone());
        let frames: Vec<Frame> = images.into_iter().map(|img| Frame::new(gpu, &mut host, img)).collect();

        let preview_h = layout(&frames, subtitles.then_some(band), false, preview_width).last().map(|l| l.0.max.y).unwrap_or(0.0);
        let content_h = (preview_h + 32.0).min(vf[3] as f32 * 0.8 - BAR);
        let size = [((preview_width + 32.0) as f64).max(MIN_WIDTH), (content_h + BAR) as f64];
        let _ = host.window.request_inner_size(LogicalSize::new(size[0], size[1]));
        host.window.set_outer_position(LogicalPosition::new(
            vf[0] + (vf[2] - size[0]) / 2.0,
            (vf[1] + (vf[3] - size[1]) / 2.0 - 30.0).max(vf[1]),
        ));
        host.ctx.set_visuals(egui::Visuals::dark());
        host.reveal_after_paint(true, false);
        host.window.request_redraw();
        Ok(Finish {
            host,
            frames,
            removed: vec![],
            band,
            subtitles,
            detected: subtitles,
            max_width,
            drag: None,
            hover: None,
            hover_remove: false,
            pending: None,
        })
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
                }
                None
            }
            Pending::Remove(i) => {
                if self.frames.len() > 1 && i < self.frames.len() {
                    let f = self.frames.remove(i);
                    self.removed.push((i, f));
                }
                None
            }
            Pending::Detect { manual } => {
                let imgs: Vec<Image> = self.frames.iter().map(|f| f.image.clone()).collect();
                match stitch::detect_band(&imgs) {
                    Some(b) => {
                        self.band = b;
                        if manual {
                            b.save();
                        }
                        None
                    }
                    None if !manual => None,
                    None => Some(FinishAction::Toast("没有找到字幕".into())),
                }
            }
            Pending::Copy => match self.compose() {
                Some(img) if crate::output::copy(&img) => Some(FinishAction::Saved("长图已复制".into())),
                Some(_) => Some(FinishAction::Toast("复制失败".into())),
                None => Some(FinishAction::Toast("拼接失败".into())),
            },
            Pending::Stitch => {
                match self.compose() {
                    Some(img) => {
                        let folder = crate::prefs::save_folder();
                        let _ = std::fs::create_dir_all(&folder);
                        let name = if self.subtitles { "台词长图" } else { "长图" };
                        crate::output::write(&img, &folder.join(format!("{name} {}.png", crate::output::stamp())));
                        crate::output::copy(&img);
                        Some(FinishAction::Saved("长图已保存并复制".into()))
                    }
                    None => Some(FinishAction::Toast("拼接失败".into())),
                }
            }
        }
    }

    fn compose(&self) -> Option<Image> {
        let imgs: Vec<Image> = self.frames.iter().map(|f| f.image.clone()).collect();
        stitch::compose(&imgs, self.subtitles.then_some(self.band))
    }

    fn paint(&mut self, gpu: &Gpu) {
        let Finish { host, frames, band, subtitles, detected, max_width, drag, hover, hover_remove, pending, .. } = self;
        let max_width = *max_width;
        host.paint(gpu, false, |ctx| {
            if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Z)) {
                *pending = Some(Pending::Undo);
            }
            ctx.root_ui(|root| {
            egui::Panel::bottom("bar")
                .exact_size(BAR)
                .frame(egui::Frame::NONE.fill(gray(0.12, 1.0)))
                .show_separator_line(false)
                .show(root, |ui| {
                    let r = ui.max_rect();
                    ui.painter().hline(r.x_range(), r.top() + 0.5, Stroke::new(1.0, gray(1.0, 0.1)));
                    let y = r.center().y - BUTTON_H / 2.0;
                    let (sw, toggled) = segmented(ui, r.left() + 16.0, y, ["直接拼接", "台词模式"], *subtitles);
                    if let Some(on) = toggled {
                        *subtitles = on;
                        *drag = None;
                        crate::prefs::set_numbers(SUBTITLE_KEY, Some(&[if on { 1.0 } else { 0.0 }]));
                        if on && !*detected {
                            *detected = true;
                            *pending = Some(Pending::Detect { manual: false });
                        }
                    }
                    if *subtitles {
                        let (_, detect) = button(ui, r.left() + 16.0 + sw + 10.0, y, "自动对准字幕", false, true);
                        if detect {
                            *pending = Some(Pending::Detect { manual: true });
                        }
                    }
                    let ws = button_width(ui, "保存长图");
                    let x_save = r.right() - 16.0 - ws;
                    let (_, st) = button(ui, x_save, y, "保存长图", true, true);
                    let (_, copy) = button(ui, x_save - 8.0 - button_width(ui, "仅复制"), y, "仅复制", false, true);
                    // ⌘C 在 egui 里是单独的复制事件
                    if copy || ui.input(|i| i.events.contains(&egui::Event::Copy)) {
                        *pending = Some(Pending::Copy);
                    }
                    if st || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        *pending = Some(Pending::Stitch);
                    }
                });
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(gray(0.12, 1.0))).show(root, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    let available = ui.available_width();
                    let width = (available - 32.0).min(max_width).max(50.0);
                    let subtitles = *subtitles;
                    let items = layout(frames, subtitles.then_some(*band), drag.is_some(), width);
                    let total = items.last().map(|l| l.0.max.y).unwrap_or(0.0);
                    let (outer, _) = ui.allocate_exact_size(Vec2::new(available, total + 32.0), Sense::hover());
                    let origin = Pos2::new(outer.min.x + ((available - width) / 2.0).round(), outer.min.y + 16.0);
                    let area = Rect::from_min_size(origin, Vec2::new(width, total));
                    let resp = ui.interact(area, ui.id().with("preview"), Sense::click_and_drag());
                    let painter = ui.painter_at(outer);
                    let at = |r: Rect| r.translate(origin.to_vec2());

                    for (i, (r, sy, sh)) in items.iter().enumerate() {
                        let f = &frames[i];
                        let fh = f.image.height as f32;
                        let uv = Rect::from_min_max(Pos2::new(0.0, sy / fh), Pos2::new(1.0, (sy + sh) / fh));
                        painter.image(f.tex, at(*r), uv, Color32::WHITE);
                    }
                    // 第一张整张图的位置，字幕框按它换算，和当前显示多少无关
                    let first = &frames[0].image;
                    let cover = Rect::from_min_size(origin, Vec2::new(width, width * first.height as f32 / first.width as f32));
                    let b = Rect::from_min_max(
                        Pos2::new(cover.min.x, cover.min.y + band.top as f32 * cover.height()),
                        Pos2::new(cover.max.x, cover.min.y + band.bottom as f32 * cover.height()),
                    );
                    if subtitles {
                        if drag.is_some() {
                            // 拖动时第一张整张显示，遮暗不会进入长图的部分
                            painter.rect_filled(Rect::from_min_max(Pos2::new(cover.min.x, b.max.y), cover.max), 0, Color32::from_black_alpha(140));
                        }
                        painter.rect_filled(b, 0, ACCENT.gamma_multiply(0.08));
                        painter.rect_stroke(b.shrink(1.0), 0, Stroke::new(2.0, ACCENT), StrokeKind::Middle);
                        for y in [b.min.y, b.max.y] {
                            let g = Rect::from_center_size(Pos2::new(b.center().x, y), Vec2::new(36.0, 6.0));
                            painter.rect(g, 3, ACCENT, Stroke::new(1.0, Color32::WHITE), StrokeKind::Middle);
                        }
                    }
                    // 台词模式下第一张承载字幕框，不能删
                    let first_removable = if subtitles { 1 } else { 0 };
                    let can_remove = frames.len() > 1;
                    for (r, _, _) in items.iter().skip(1) {
                        let r = at(*r);
                        painter.rect_filled(Rect::from_min_size(r.min, Vec2::new(r.width(), 1.0)), 0, gray(1.0, 0.18));
                    }

                    let remove_rect = |r: Rect| Rect::from_center_size(Pos2::new(r.max.x - 11.0 - 6.0, r.center().y), Vec2::splat(22.0));
                    let hit = |p: Pos2| -> Option<DragKind> {
                        if !subtitles || p.x < b.min.x || p.x > b.max.x {
                            return None;
                        }
                        if (p.y - b.min.y).abs() <= 6.0 {
                            Some(DragKind::Top)
                        } else if (p.y - b.max.y).abs() <= 6.0 {
                            Some(DragKind::Bottom)
                        } else if b.contains(p) {
                            Some(DragKind::Move)
                        } else {
                            None
                        }
                    };
                    let pointer = resp.hover_pos();
                    let (h, on_remove) = match pointer {
                        // 字幕框底边和第二张图相接，抓得到字幕框时不算停在图上
                        Some(p) if drag.is_none() && hit(p).is_none() => {
                            let h = items.iter().position(|(r, _, _)| at(*r).contains(p));
                            let on = can_remove && h.is_some_and(|h| h >= first_removable && remove_rect(at(items[h].0)).contains(p));
                            (h, on)
                        }
                        _ => (None, false),
                    };
                    *hover = h;
                    *hover_remove = on_remove;
                    if let Some(h) = h.filter(|h| *h >= first_removable && can_remove) {
                        let r = at(items[h].0);
                        painter.rect_filled(r, 0, gray(1.0, 0.08));
                        let br = remove_rect(r);
                        painter.circle_filled(br.center(), 11.0, gray(if on_remove { 0.28 } else { 0.08 }, 0.9));
                        crate::icons::draw(&painter, "xmark", 10.0, br.center(), Color32::WHITE);
                    }

                    // 拖动字幕框
                    if resp.drag_started() {
                        // 移动一小段后才算拖动，这时指针已经离开边线，要按按下时的位置判断抓的是哪里
                        if let Some(p) = ui.input(|i| i.pointer.press_origin()) {
                            if let Some(k) = hit(p) {
                                *drag = Some((k, p.y, *band));
                                ctx.request_repaint();
                            }
                        }
                    }
                    if resp.clicked() && on_remove {
                        if let Some(h) = h {
                            *pending = Some(Pending::Remove(h));
                        }
                    }
                    if let (Some((kind, start_y, start)), Some(p)) = (*drag, resp.interact_pointer_pos()) {
                        let dy = ((p.y - start_y) / cover.height().max(1.0)) as f64;
                        let mut nb = start;
                        match kind {
                            DragKind::Top => nb.top = (start.top + dy).min(start.bottom - SubtitleBand::MIN_HEIGHT),
                            DragKind::Bottom => nb.bottom = (start.bottom + dy).max(start.top + SubtitleBand::MIN_HEIGHT),
                            DragKind::Move => {
                                let shift = dy.clamp(-start.top, 1.0 - start.bottom);
                                nb.top = start.top + shift;
                                nb.bottom = start.bottom + shift;
                            }
                        }
                        *band = nb.clamped();
                    }
                    if resp.drag_stopped() && drag.take().is_some() {
                        band.save();
                        ctx.request_repaint();
                    }
                    let cursor = match drag.map(|d| d.0).or_else(|| pointer.and_then(hit)) {
                        Some(DragKind::Top | DragKind::Bottom) => Some(CursorIcon::ResizeVertical),
                        Some(DragKind::Move) if drag.is_some() => Some(CursorIcon::Grabbing),
                        Some(DragKind::Move) => Some(CursorIcon::Grab),
                        None if on_remove => Some(CursorIcon::PointingHand),
                        None => None,
                    };
                    if let Some(c) = cursor {
                        ctx.set_cursor_icon(c);
                    }
                });
            });
            });
        });
    }
}
