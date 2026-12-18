//! 连续截图结束后的两个窗口：拼长图（本文件）和逐张保存（gallery.rs）。
//! 拼长图窗口预览拼接结果，可以删掉不要的图。直接拼接时相邻两张之间有一条分界线，默认锁定，拖动画面是上下滚动；
//! 解锁后拖上面那张或下面那张，就是把它往分界线里推（裁掉更多）或往外拉（保留更多）。
//! 打开台词模式后只保留每张的字幕区，字幕区可以拖动调整。

use std::sync::Arc;

use egui::{Align2, Color32, CursorIcon, Pos2, Rect, Sense, Stroke, Vec2};
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::annot::ACCENT;
use crate::capture::{Image, MonitorInfo};
use crate::gfx::{Gpu, Host};
use crate::stitch::{self, Cut, SubtitleBand, Trim};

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

    /// 调试：在拼长图窗口里模拟鼠标。`at` 是相对参照点的位置（点）；参照点在 `target` 给出时按上一帧重新取，否则沿用上次的
    pub fn debug_pointer(&mut self, gpu: &Gpu, target: Option<DebugAt>, at: (f32, f32), button: Option<bool>) {
        let View::Stitch(f) = self else { return };
        if let Some(t) = target {
            f.debug_anchor = match t {
                DebugAt::Seam(i) => f.debug_locks.get(i).copied(),
                DebugAt::Bar => f.debug_bar,
                DebugAt::Band => f.debug_band,
            };
        }
        let Some(c) = f.debug_anchor else { return };
        let scale = f.host.window.scale_factor();
        let pos = winit::dpi::PhysicalPosition::new((c.x + at.0) as f64 * scale, (c.y + at.1) as f64 * scale);
        let device_id = winit::event::DeviceId::dummy();
        f.window_event(gpu, &WindowEvent::CursorMoved { device_id, position: pos });
        if let Some(pressed) = button {
            let state = if pressed { winit::event::ElementState::Pressed } else { winit::event::ElementState::Released };
            f.window_event(gpu, &WindowEvent::MouseInput { device_id, state, button: winit::event::MouseButton::Left });
        }
        f.host.window.request_redraw();
    }

    /// 调试：模拟触控板滚动，`dy` 为正时内容往下移
    pub fn debug_wheel(&mut self, gpu: &Gpu, dy: f64) {
        let View::Stitch(f) = self else { return };
        let delta = winit::event::MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(0.0, dy));
        let device_id = winit::event::DeviceId::dummy();
        f.window_event(gpu, &WindowEvent::MouseWheel { device_id, delta, phase: winit::event::TouchPhase::Moved });
        f.host.window.request_redraw();
    }

    /// 调试：切换台词模式，和点底栏的切换按钮一样
    pub fn debug_subtitles(&mut self) {
        let View::Stitch(f) = self else { return };
        f.subtitles = !f.subtitles;
        f.unlocked = None;
        if f.subtitles && !f.detected {
            f.detected = true;
            f.pending = Some(Pending::Detect { manual: false });
        }
        f.host.window.request_redraw();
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

/// 预览区里正在拖的东西。都记下按下时的位置和数值，按总位移算，布局重排不会让拖动越拖越偏。
#[derive(Clone, Copy)]
enum Grab {
    /// 台词模式的字幕框
    Band(DragKind, f32, SubtitleBand),
    /// 解锁的分界线：`upper` 为 true 时拖的是线上面那张（改它底部裁掉的行数），否则是下面那张（改顶部）
    Seam { seam: usize, upper: bool, start_y: f32, start_trim: u32, start_scroll: f32 },
    /// 拖动画面滚动
    Scroll { start_y: f32, start_scroll: f32 },
    /// 拖滚动条
    Bar { start_y: f32, start_scroll: f32 },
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

/// 拼长图里所有参考线（分界线、字幕框）用的黄色，和画在黄色上的深色
const GUIDE: Color32 = Color32::from_rgb(255, 196, 38);
const INK: Color32 = Color32::from_rgb(64, 44, 0);

/// 横跨图片的参考线。底下垫一条半透明深色线，在白底和深色画面上都看得清
fn guide_line(painter: &egui::Painter, x: egui::Rangef, y: f32, dashed: bool) {
    painter.hline(x, y, Stroke::new(3.5, Color32::from_black_alpha(60)));
    if dashed {
        let pts = [Pos2::new(x.min, y), Pos2::new(x.max, y)];
        painter.extend(egui::Shape::dashed_line(&pts, Stroke::new(2.0, GUIDE), 9.0, 6.0));
    } else {
        painter.hline(x, y, Stroke::new(2.0, GUIDE));
    }
}

/// 黄色胶囊：分界线上的按钮和字幕框的抓手
fn guide_pill(painter: &egui::Painter, rect: Rect, hovered: bool) {
    let r = rect.height() / 2.0;
    painter.rect_filled(rect.translate(Vec2::new(0.0, 1.0)).expand(1.0), r + 1.0, Color32::from_black_alpha(70));
    painter.rect_filled(rect, r, if hovered { GUIDE.lerp_to_gamma(Color32::WHITE, 0.25) } else { GUIDE });
}

/// 两个叠在一起的箭头，指向分界线，提示可以把这一侧推进线里
fn guide_chevrons(painter: &egui::Painter, tip: Pos2, down: bool) {
    let dir = if down { 1.0 } else { -1.0 };
    for k in 0..2 {
        let y = tip.y - dir * k as f32 * 7.0;
        let pts = vec![Pos2::new(tip.x - 8.0, y - dir * 5.0), Pos2::new(tip.x, y), Pos2::new(tip.x + 8.0, y - dir * 5.0)];
        painter.add(egui::Shape::line(pts.clone(), Stroke::new(4.5, Color32::from_black_alpha(70))));
        painter.add(egui::Shape::line(pts, Stroke::new(2.5, GUIDE)));
    }
}

/// 竖直方向的渐变矩形
fn vgradient(painter: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut m = egui::Mesh::default();
    m.colored_vertex(rect.left_top(), top);
    m.colored_vertex(rect.right_top(), top);
    m.colored_vertex(rect.left_bottom(), bottom);
    m.colored_vertex(rect.right_bottom(), bottom);
    m.add_triangle(0, 1, 2);
    m.add_triangle(1, 3, 2);
    painter.add(egui::Shape::mesh(m));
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

/// 调试脚本模拟鼠标时的参照点
#[derive(Clone, Copy)]
pub enum DebugAt {
    /// 第几条分界线中间的按钮
    Seam(usize),
    /// 滚动条的滑块
    Bar,
    /// 字幕框下边的中点
    Band,
}

/// 删掉的一张图。只记它自己和前后两张靠着它的那条边原来的裁剪，撤销时其他分界线保持删除后的调整
struct Removed {
    index: usize,
    frame: Frame,
    trim: Trim,
    prev_bottom: Option<u32>,
    next_top: Option<u32>,
}

pub struct Finish {
    pub host: Host,
    frames: Vec<Frame>,
    /// 每张图上下裁掉的行数（直接拼接），和 frames 一一对应
    trims: Vec<Trim>,
    /// 删掉的图，撤销时放回去
    removed: Vec<Removed>,
    /// 解锁的分界线（第 i 条在第 i 张和第 i + 1 张之间），同一时间只解锁一条
    unlocked: Option<usize>,
    /// 预览区滚动到的位置（点）。拖分界线上面那张时为了让线不动，可以暂时超出范围，松手后弹回
    scroll: f32,
    band: SubtitleBand,
    /// 台词模式：只拼每张的字幕区
    subtitles: bool,
    /// 已经自动对准过。只在第一次进入台词模式时做，来回切换不会冲掉手动调整
    detected: bool,
    max_width: f32,
    grab: Option<Grab>,
    hover: Option<usize>,
    hover_remove: bool,
    pending: Option<Pending>,
    /// 上一帧各条分界线中间的按钮、滚动条滑块、字幕框下边的中心，调试脚本用
    debug_locks: Vec<Pos2>,
    debug_bar: Option<Pos2>,
    debug_band: Option<Pos2>,
    debug_anchor: Option<Pos2>,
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
fn layout(frames: &[Frame], cut: Cut, whole_first: bool, width: f32) -> Vec<(Rect, f32, f32)> {
    let mut y = 0.0;
    frames
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let s = width / f.image.width as f32;
            let cut = if whole_first && i == 0 { Cut::Whole } else { cut };
            let (sy, sh) = stitch::source_rows(i, f.image.height, cut);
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
        let trims = stitch::detect_trims(&images);
        let frames: Vec<Frame> = images.into_iter().map(|img| Frame::new(gpu, &mut host, img)).collect();

        let cut = if subtitles { Cut::Band(band) } else { Cut::Trim(&trims) };
        let preview_h = layout(&frames, cut, false, preview_width).last().map(|l| l.0.max.y).unwrap_or(0.0);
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
            trims,
            removed: vec![],
            unlocked: None,
            scroll: 0.0,
            band,
            subtitles,
            detected: subtitles,
            max_width,
            grab: None,
            hover: None,
            hover_remove: false,
            pending: None,
            debug_locks: vec![],
            debug_bar: None,
            debug_band: None,
            debug_anchor: None,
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
                if let Some(r) = self.removed.pop() {
                    let i = r.index.min(self.frames.len());
                    self.frames.insert(i, r.frame);
                    self.trims.insert(i, r.trim);
                    if let (Some(b), Some(t)) = (r.prev_bottom, i.checked_sub(1).and_then(|p| self.trims.get_mut(p))) {
                        t.bottom = b;
                    }
                    if let (Some(top), Some(t)) = (r.next_top, self.trims.get_mut(i + 1)) {
                        t.top = top;
                    }
                    self.unlocked = None;
                }
                None
            }
            Pending::Remove(i) => {
                if self.frames.len() > 1 && i < self.frames.len() {
                    let prev_bottom = i.checked_sub(1).map(|p| self.trims[p].bottom);
                    let next_top = self.trims.get(i + 1).map(|t| t.top);
                    let frame = self.frames.remove(i);
                    let trim = self.trims.remove(i);
                    self.removed.push(Removed { index: i, frame, trim, prev_bottom, next_top });
                    self.unlocked = None;
                    // 前后两张变成相邻，重新找它们的重叠；删的是第一张或最后一张时，新的头尾保留完整
                    if i == 0 {
                        self.trims[0].top = 0;
                    } else if i == self.frames.len() {
                        self.trims[i - 1].bottom = 0;
                    } else {
                        let (above, below) = self.trims.split_at_mut(i);
                        stitch::redetect_pair(&self.frames[i - 1].image, &self.frames[i].image, &mut above[i - 1], &mut below[0]);
                    }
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
        stitch::compose(&imgs, if self.subtitles { Cut::Band(self.band) } else { Cut::Trim(&self.trims) })
    }

    fn paint(&mut self, gpu: &Gpu) {
        let Finish { host, frames, trims, unlocked, scroll, band, subtitles, detected, max_width, grab, hover, hover_remove, pending, debug_locks, debug_bar, debug_band, .. } =
            self;
        let max_width = *max_width;
        host.paint(gpu, false, |ctx| {
            if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Z)) {
                *pending = Some(Pending::Undo);
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                *unlocked = None;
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
                        *grab = None;
                        *unlocked = None;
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
                let view = ui.max_rect();
                let width = (view.width() - 32.0).min(max_width).max(50.0);
                let subtitles = *subtitles;
                let resp = ui.interact(view, ui.id().with("preview"), Sense::click_and_drag());
                let pointer_down = ui.input(|i| i.pointer.primary_down());
                let latest_y = ui.input(|i| i.pointer.latest_pos()).map(|p| p.y);
                let ppp = ctx.pixels_per_point();
                // 第一张整张图在预览里的高度，字幕框按它换算，和当前显示多少无关
                let first = &frames[0].image;
                let cover_h = width * first.height as f32 / first.width as f32;

                // 松手：结束拖动
                if grab.is_some() && !pointer_down {
                    if matches!(grab.take(), Some(Grab::Band(..))) {
                        band.save();
                    }
                    ctx.request_repaint();
                }
                // 拖字幕框和分界线会改变布局，先更新，再排版
                match (*grab, latest_y) {
                    (Some(Grab::Band(kind, start_y, start)), Some(py)) => {
                        let dy = ((py - start_y) / cover_h.max(1.0)) as f64;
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
                    (Some(Grab::Seam { seam, upper, start_y, start_trim, start_scroll }), Some(py)) => {
                        let i = if upper { seam } else { seam + 1 };
                        let img = &frames[i].image;
                        let s = width / img.width as f32;
                        let steps = ((py - start_y) / s).round() as i64;
                        if upper {
                            // 往下拖：上面那张往线里推，底部裁掉更多
                            let max = img.height as i64 - trims[i].top as i64 - stitch::MIN_KEEP as i64;
                            let v = (start_trim as i64 + steps).clamp(0, max.max(0)) as u32;
                            trims[i].bottom = v;
                            // 线以上的内容变矮多少就往回滚多少，分界线停在原处，画面跟着手走
                            *scroll = start_scroll - (v as f32 - start_trim as f32) * s;
                        } else {
                            // 往上拖：下面那张往线里推，顶部裁掉更多
                            let max = img.height as i64 - trims[i].bottom as i64 - stitch::MIN_KEEP as i64;
                            trims[i].top = (start_trim as i64 - steps).clamp(0, max.max(0)) as u32;
                        }
                    }
                    _ => {}
                }

                let cut = if subtitles { Cut::Band(*band) } else { Cut::Trim(trims) };
                let items = layout(frames, cut, matches!(grab, Some(Grab::Band(..))), width);
                let total = items.last().map(|l| l.0.max.y).unwrap_or(0.0);
                let content_h = total + 32.0;
                let max_scroll = (content_h - view.height()).max(0.0);
                let track = Rect::from_min_max(Pos2::new(view.max.x - 10.0, view.min.y + 3.0), Pos2::new(view.max.x - 4.0, view.max.y - 3.0));
                let thumb_h = (track.height() * view.height() / content_h).clamp(28.0, track.height());

                match (*grab, latest_y) {
                    (Some(Grab::Scroll { start_y, start_scroll }), Some(py)) => *scroll = start_scroll - (py - start_y),
                    (Some(Grab::Bar { start_y, start_scroll }), Some(py)) => {
                        *scroll = start_scroll + (py - start_y) * max_scroll / (track.height() - thumb_h).max(1.0);
                    }
                    _ => {}
                }
                if ui.rect_contains_pointer(view) {
                    *scroll -= ui.input(|i| i.smooth_scroll_delta.y);
                }
                // 拖分界线上面那张时允许暂时超出范围，其他时候收回范围内；超出的部分松手后弹回去
                if !matches!(grab, Some(Grab::Seam { .. })) {
                    let target = scroll.clamp(0.0, max_scroll);
                    if grab.is_some() || (*scroll - target).abs() < 0.5 {
                        *scroll = target;
                    } else {
                        *scroll = target + (*scroll - target) * 0.7;
                        ctx.request_repaint();
                    }
                }

                let origin = Pos2::new(
                    view.min.x + ((view.width() - width) / 2.0).round(),
                    ((view.min.y + 16.0 - *scroll) * ppp).round() / ppp,
                );
                let area = Rect::from_min_size(origin, Vec2::new(width, total));
                let painter = ui.painter_at(view);
                let at = |r: Rect| r.translate(origin.to_vec2());

                for (i, (r, sy, sh)) in items.iter().enumerate() {
                    let f = &frames[i];
                    let fh = f.image.height as f32;
                    let uv = Rect::from_min_max(Pos2::new(0.0, sy / fh), Pos2::new(1.0, (sy + sh) / fh));
                    painter.image(f.tex, at(*r), uv, Color32::WHITE);
                }
                let cover = Rect::from_min_size(origin, Vec2::new(width, cover_h));
                let b = Rect::from_min_max(
                    Pos2::new(cover.min.x, cover.min.y + band.top as f32 * cover.height()),
                    Pos2::new(cover.max.x, cover.min.y + band.bottom as f32 * cover.height()),
                );
                let pointer = resp.hover_pos();
                let band_hit = |p: Pos2| -> Option<DragKind> {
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
                if subtitles {
                    if matches!(grab, Some(Grab::Band(..))) {
                        // 拖动时第一张整张显示，遮暗不会进入长图的部分
                        painter.rect_filled(Rect::from_min_max(Pos2::new(cover.min.x, b.max.y), cover.max), 0, Color32::from_black_alpha(140));
                    }
                    *debug_band = Some(Pos2::new(b.center().x, b.max.y));
                    painter.rect_filled(b, 0, GUIDE.gamma_multiply(0.1));
                    for x in [b.min.x + 1.0, b.max.x - 1.0] {
                        painter.vline(x, b.y_range(), Stroke::new(2.0, GUIDE.gamma_multiply(0.7)));
                    }
                    // 正在拖或者指针停在上面的那条边，抓手亮一些
                    let active = match *grab {
                        Some(Grab::Band(k, ..)) => Some(k),
                        _ => pointer.and_then(band_hit),
                    };
                    for (y, kind) in [(b.min.y, DragKind::Top), (b.max.y, DragKind::Bottom)] {
                        guide_line(&painter, b.x_range(), y, false);
                        let lit = active == Some(kind) || active == Some(DragKind::Move);
                        guide_pill(&painter, Rect::from_center_size(Pos2::new(b.center().x, y), Vec2::new(36.0, 10.0)), lit);
                    }
                } else {
                    for (r, _, _) in items.iter().skip(1) {
                        let r = at(*r);
                        painter.hline(r.x_range(), r.min.y, Stroke::new(1.0, gray(1.0, 0.18)));
                    }
                }

                // 分界线：第 j 条是第 j + 1 张的上边。中间的黄色按钮显示点了以后会做什么：铅笔是开始调整，对勾是调整完毕
                let seams: Vec<f32> = if subtitles { vec![] } else { items.iter().skip(1).map(|(r, _, _)| at(*r).min.y).collect() };
                let unlocked_seam = unlocked.filter(|j| *j < seams.len());
                let pill_rect = |y: f32| Rect::from_center_size(Pos2::new(area.center().x, y), Vec2::new(44.0, 24.0));
                let on_pill = grab.is_none() && pointer.is_some_and(|p| seams.iter().any(|y| pill_rect(*y).expand(3.0).contains(p)));
                // 按住解锁的分界线两侧的图可以调整，返回是不是线上面那张
                let seam_hit = |p: Pos2| -> Option<bool> {
                    let j = unlocked_seam?;
                    if p.x < area.min.x || p.x > area.max.x {
                        return None;
                    }
                    if at(items[j].0).contains(p) {
                        Some(true)
                    } else if at(items[j + 1].0).contains(p) {
                        Some(false)
                    } else {
                        None
                    }
                };

                if let Some(j) = unlocked_seam {
                    let (upper, lower, y) = (at(items[j].0), at(items[j + 1].0), seams[j]);
                    // 遮暗分界线两侧以外的图，让人知道现在调的是哪两张
                    let keep = upper.union(lower);
                    painter.rect_filled(Rect::from_min_max(area.min, Pos2::new(area.max.x, keep.min.y)), 0, Color32::from_black_alpha(110));
                    painter.rect_filled(Rect::from_min_max(Pos2::new(area.min.x, keep.max.y), area.max), 0, Color32::from_black_alpha(110));
                    // 靠近分界线的地方渐渐变暗，像是画面从这里被送进线里；正在拖或指针所在的那一侧更明显
                    let dragging = match *grab {
                        Some(Grab::Seam { upper, .. }) => Some(upper),
                        _ => None,
                    };
                    let active = dragging.or_else(|| pointer.filter(|_| !on_pill).and_then(seam_hit));
                    let shade = |side: bool| Color32::from_black_alpha(if active == Some(side) { 150 } else { 70 });
                    let top = Rect::from_min_max(Pos2::new(area.min.x, (y - 96.0).max(upper.min.y)), Pos2::new(area.max.x, y));
                    vgradient(&painter, top, Color32::TRANSPARENT, shade(true));
                    let bottom = Rect::from_min_max(Pos2::new(area.min.x, y), Pos2::new(area.max.x, (y + 96.0).min(lower.max.y)));
                    vgradient(&painter, bottom, shade(false), Color32::TRANSPARENT);
                    // 箭头指向分界线；拖动时只留正在拖的那一侧
                    if dragging != Some(false) {
                        guide_chevrons(&painter, Pos2::new(area.center().x, y - 22.0), true);
                    }
                    if dragging != Some(true) {
                        guide_chevrons(&painter, Pos2::new(area.center().x, y + 22.0), false);
                    }
                }
                for (j, y) in seams.iter().enumerate() {
                    guide_line(&painter, area.x_range(), *y, unlocked_seam == Some(j));
                }

                // 删除按钮。台词模式下第一张承载字幕框，不能删
                let first_removable = if subtitles { 1 } else { 0 };
                let can_remove = frames.len() > 1;
                let remove_rect = |r: Rect| Rect::from_center_size(Pos2::new(r.max.x - 11.0 - 6.0, r.center().y), Vec2::splat(22.0));
                let (h, on_remove) = match pointer {
                    // 字幕框底边和第二张图相接，抓得到字幕框时不算停在图上
                    Some(p) if grab.is_none() && !on_pill && band_hit(p).is_none() && seam_hit(p).is_none() => {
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
                if resp.clicked() && on_remove {
                    if let Some(h) = h {
                        *pending = Some(Pending::Remove(h));
                    }
                }

                // 分界线上的按钮：后注册的在上层，点它不会落到预览上
                *debug_locks = seams.iter().map(|y| pill_rect(*y).center()).collect();
                for (j, y) in seams.iter().enumerate() {
                    let r = pill_rect(*y);
                    let pr = ui.interact(r.expand(3.0), ui.id().with(("seam", j)), Sense::click());
                    let editing = unlocked_seam == Some(j);
                    guide_pill(&painter, r, pr.hovered() && grab.is_none());
                    let (icon, size) = if editing { ("checkmark", 13.0) } else { ("pencil", 15.0) };
                    crate::icons::draw(&painter, icon, size, r.center(), INK);
                    if pr.clicked() {
                        *unlocked = if editing { None } else { Some(j) };
                    }
                }

                // 滚动条
                if max_scroll > 0.0 {
                    let t = (*scroll / max_scroll).clamp(0.0, 1.0);
                    let thumb = Rect::from_min_size(
                        Pos2::new(track.min.x, track.min.y + (track.height() - thumb_h) * t),
                        Vec2::new(track.width(), thumb_h),
                    );
                    *debug_bar = Some(thumb.center());
                    let br = ui.interact(track.expand2(Vec2::new(4.0, 0.0)), ui.id().with("scrollbar"), Sense::drag());
                    let active = br.hovered() || matches!(grab, Some(Grab::Bar { .. }));
                    painter.rect_filled(thumb, 3, gray(1.0, if active { 0.45 } else { 0.25 }));
                    if br.drag_started() && grab.is_none() {
                        if let Some(p) = ui.input(|i| i.pointer.press_origin()) {
                            *grab = Some(Grab::Bar { start_y: p.y, start_scroll: *scroll });
                        }
                    }
                }

                if resp.drag_started() && grab.is_none() {
                    // 移动一小段后才算拖动，这时指针已经离开按下的位置，要按按下时的位置判断抓的是哪里
                    if let Some(p) = ui.input(|i| i.pointer.press_origin()) {
                        *grab = Some(if let Some(k) = band_hit(p) {
                            Grab::Band(k, p.y, *band)
                        } else if let (Some(upper), Some(j)) = (seam_hit(p), unlocked_seam) {
                            let start_trim = if upper { trims[j].bottom } else { trims[j + 1].top };
                            Grab::Seam { seam: j, upper, start_y: p.y, start_trim, start_scroll: *scroll }
                        } else {
                            Grab::Scroll { start_y: p.y, start_scroll: *scroll }
                        });
                        ctx.request_repaint();
                    }
                }

                let cursor = match *grab {
                    Some(Grab::Band(k, ..)) => Some(if k == DragKind::Move { CursorIcon::Grabbing } else { CursorIcon::ResizeVertical }),
                    Some(Grab::Seam { .. }) => Some(CursorIcon::ResizeVertical),
                    Some(Grab::Scroll { .. }) => Some(CursorIcon::Grabbing),
                    Some(Grab::Bar { .. }) => None,
                    None => match pointer {
                        _ if on_pill || on_remove => Some(CursorIcon::PointingHand),
                        Some(p) if seam_hit(p).is_some() => Some(CursorIcon::ResizeVertical),
                        Some(p) => match band_hit(p) {
                            Some(DragKind::Top | DragKind::Bottom) => Some(CursorIcon::ResizeVertical),
                            Some(DragKind::Move) => Some(CursorIcon::Grab),
                            None => None,
                        },
                        None => None,
                    },
                };
                if let Some(c) = cursor {
                    ctx.set_cursor_icon(c);
                }
            });
            });
        });
    }
}
