//! 截图遮罩：先冻结所有屏幕画面，再在每块屏幕上盖一个窗口让用户框选、标注。
//! 坐标都以点为单位、原点在屏幕左上角；选区对齐到物理像素。

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, CursorIcon, Key, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::annot::{ACCENT, Annotation, MosaicMap, PALETTE, Tool, constrained};
use crate::capture::{self, Capturer, Image, MonitorInfo, Shot};
use crate::gfx::{Gpu, Host, Painted};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// 普通区域截图
    Edit,
    /// 连续截图选区域：工具栏只有“取消”和“开始连续截图”
    Pick,
}

pub enum Outcome {
    /// 关闭遮罩，什么都不做
    Close,
    Copy(Image),
    Save(Image),
    /// 图片和它在屏幕上的位置（全局坐标，点）
    Pin(Image, [f64; 4]),
    Color(String),
    /// 连续截图选好的区域（全局坐标，点）和所在屏幕
    Picked([f64; 4], MonitorInfo),
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Creating(Pos2),
    Selected,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Handle {
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    None,
    Move(Pos2, Rect),
    Resize(Handle, Rect),
    Annotate,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BarItem {
    Tool(Tool),
    Color(usize),
    Undo,
    Pin,
    Save,
    Copy,
    Cancel,
    Start,
    Separator,
}

const START_TITLE: &str = "开始连续截图";

impl BarItem {
    fn symbol(self) -> Option<&'static str> {
        Some(match self {
            BarItem::Tool(t) => t.symbol(),
            BarItem::Undo => "arrow.uturn.backward",
            BarItem::Pin => "pin",
            BarItem::Save => "square.and.arrow.down",
            BarItem::Copy => "checkmark",
            BarItem::Cancel => "xmark",
            _ => return None,
        })
    }

    fn tip(self) -> Option<&'static str> {
        Some(match self {
            BarItem::Tool(t) => t.tip(),
            BarItem::Color(_) => "颜色",
            BarItem::Undo => "撤销（⌘Z）",
            BarItem::Pin => "钉在桌面（P）",
            BarItem::Save => "保存到截图文件夹（⌘S）",
            BarItem::Copy => "复制并完成（回车）",
            BarItem::Cancel => "取消（Esc）",
            BarItem::Start => "确定区域（回车）",
            BarItem::Separator => return None,
        })
    }
}

/// 正在输入的文字
struct TextInput {
    /// 文字左上角
    pos: Pos2,
    text: String,
    color: Color32,
    focused_once: bool,
}

/// 一块屏幕上遮罩的状态
pub struct View {
    pub monitor: MonitorInfo,
    capturer: Capturer,
    shot: Option<Shot>,
    texture: Option<(wgpu::Texture, egui::TextureId)>,
    mosaic: Option<(wgpu::Texture, MosaicMap)>,
    /// 需要释放的纹理
    freed: Vec<egui::TextureId>,
    window_rects: Vec<Rect>,
    phase: Phase,
    drag: Drag,
    selection: Option<Rect>,
    hover: Option<Rect>,
    mouse: Pos2,
    shift: bool,
    annotations: Vec<Annotation>,
    current: Option<Annotation>,
    tool: Option<Tool>,
    color: usize,
    text: Option<TextInput>,
    last_press: Option<(Instant, Pos2)>,
    /// 这一帧做出的决定，画完后由 Overlay 处理
    request: Option<Request>,
    /// 这一帧在这块屏幕上按下了鼠标
    pressed: bool,
    /// 这一帧右键清空了选区，其他屏幕重新显示悬停高亮
    deactivate: bool,
    /// 鼠标停在工具栏的哪一项上、从什么时候开始
    tip: Option<(BarItem, Instant)>,
}

pub struct Screen {
    pub host: Host,
    pub v: View,
}

enum Request {
    Close,
    Copy,
    Save,
    Pin,
    Start,
    Color(String),
}

pub struct Overlay {
    pub screens: Vec<Screen>,
    /// 遮罩打开时的模式；关闭时为 None
    pub mode: Option<Mode>,
    active: Option<usize>,
}

const OFFSCREEN: Pos2 = Pos2::new(-1000.0, -1000.0);

impl Screen {
    fn release(&mut self) {
        self.v.release_textures();
        for id in self.v.freed.drain(..) {
            self.host.free_texture(id);
        }
    }
}

impl Overlay {
    /// 每块屏幕建一个遮罩窗口，平时全透明地留在屏幕上
    pub fn new(el: &ActiveEventLoop, gpu: &Gpu, monitors: &[MonitorInfo]) -> Result<Overlay, String> {
        let capturers = capture::prepare(monitors)?;
        let mut screens = Vec::new();
        for (m, capturer) in monitors.iter().zip(capturers) {
            let window = Arc::new(make_window(el, m)?);
            crate::platform::configure(&window, crate::platform::Style::Overlay);
            let mut host = Host::new(gpu, window, None);
            crate::platform::park(&host.window);
            host.paint(gpu, true, |_| {});
            let v = View {
                monitor: m.clone(),
                capturer,
                shot: None,
                texture: None,
                mosaic: None,
                freed: vec![],
                window_rects: vec![],
                phase: Phase::Idle,
                drag: Drag::None,
                selection: None,
                hover: None,
                mouse: OFFSCREEN,
                shift: false,
                annotations: vec![],
                current: None,
                tool: None,
                color: 0,
                text: None,
                last_press: None,
                request: None,
                pressed: false,
                deactivate: false,
                tip: None,
            };
            screens.push(Screen { host, v });
        }
        Ok(Overlay { screens, mode: None, active: None })
    }

    pub fn monitors(&self) -> Vec<MonitorInfo> {
        self.screens.iter().map(|s| s.v.monitor.clone()).collect()
    }

    /// 关掉所有窗口（显示器变化后重建时用）
    pub fn destroy(self) {}

    pub fn capture_screen(&self, i: usize) -> Result<Shot, String> {
        capture::capture_all(&[&self.screens[i].v.capturer]).pop().unwrap_or_else(|| Err("截屏失败".into()))
    }

    /// 调试用：在第一块屏幕上框选并画几种标注，然后保存，用来检查导出结果
    pub fn debug_script(&mut self, gpu: &Gpu) -> Option<Outcome> {
        let i = self.screens.iter().position(|s| s.v.shot.is_some())?;
        let Screen { host, v } = &mut self.screens[i];
        let tb = None;
        let ctx = host.ctx.clone();
        v.on_down(&ctx, Pos2::new(100.0, 100.0), Mode::Edit, &tb);
        v.on_move(Pos2::new(500.0, 400.0), None, i);
        v.on_up(Pos2::new(500.0, 400.0));
        v.make_mosaic(gpu, host);
        let draw = |v: &mut View, tool: Tool, color: usize, pts: &[(f32, f32)]| {
            v.tool = Some(tool);
            v.color = color;
            v.last_press = None;
            v.on_down(&ctx, Pos2::new(pts[0].0, pts[0].1), Mode::Edit, &None);
            for p in &pts[1..] {
                v.on_move(Pos2::new(p.0, p.1), None, i);
            }
            let l = pts[pts.len() - 1];
            v.on_up(Pos2::new(l.0, l.1));
        };
        draw(v, Tool::Rect, 0, &[(120.0, 120.0), (220.0, 200.0)]);
        draw(v, Tool::Ellipse, 1, &[(240.0, 120.0), (340.0, 200.0)]);
        draw(v, Tool::Arrow, 2, &[(120.0, 380.0), (260.0, 240.0)]);
        draw(v, Tool::Pen, 3, &[(300.0, 250.0), (320.0, 270.0), (340.0, 250.0), (360.0, 280.0)]);
        draw(v, Tool::Mosaic, 0, &[(110.0, 130.0), (200.0, 160.0), (230.0, 180.0)]);
        let mut a = Annotation::new(Tool::Text, PALETTE[0], Pos2::new(130.0, 300.0));
        a.text = "中文 Text 123".into();
        v.annotations.push(a);
        crate::log::write(&format!("调试脚本：{} 个标注，选区 {:?}", v.annotations.len(), v.selection));
        v.tool = None;
        v.request = Some(if std::env::args().any(|a| a == "pin") { Request::Pin } else { Request::Save });
        host.window.request_redraw();
        None
    }

    pub fn is_open(&self) -> bool {
        self.mode.is_some()
    }

    pub fn index_of(&self, id: winit::window::WindowId) -> Option<usize> {
        self.screens.iter().position(|s| s.host.id() == id)
    }

    /// 截所有屏幕并显示遮罩
    pub fn begin(&mut self, gpu: &Gpu, mode: Mode) -> Result<(), String> {
        let frames = capture::window_frames();
        let capturers: Vec<&Capturer> = self.screens.iter().map(|s| &s.v.capturer).collect();
        let shots = capture::capture_all(&capturers);
        let mut ok = false;
        let mut first_err = None;
        for (s, shot) in self.screens.iter_mut().zip(shots) {
            s.v.reset();
            s.release();
            match shot {
                Ok(shot) => {
                    let tex = gpu.upload_texture("shot", shot.width, shot.height, shot.bgra, shot.bytes(), shot.stride);
                    let id = s.host.register_texture(gpu, &tex, true);
                    s.v.texture = Some((tex, id));
                    #[cfg(target_os = "macos")]
                    s.host.set_color_space(shot.color_space());
                    s.v.shot = Some(shot);
                    ok = true;
                }
                Err(e) => {
                    crate::log::write(&format!("截屏失败：{e}"));
                    first_err.get_or_insert(e);
                    continue;
                }
            }
            let f = s.v.monitor.frame;
            let bounds = s.v.bounds();
            s.v.window_rects = frames
                .iter()
                .filter_map(|r| {
                    let r = Rect::from_min_size(
                        Pos2::new((r[0] - f[0]) as f32, (r[1] - f[1]) as f32),
                        Vec2::new(r[2] as f32, r[3] as f32),
                    )
                    .intersect(bounds);
                    (r.width() >= 20.0 && r.height() >= 20.0).then_some(r)
                })
                .collect();
        }
        if !ok {
            return Err(first_err.unwrap_or_else(|| "截屏失败".into()));
        }
        self.mode = Some(mode);
        self.active = None;
        crate::platform::remember_frontmost();
        let (mx, my) = crate::platform::mouse_location();
        let mouse_screen = self.screen_at(mx, my).unwrap_or(0);
        for (i, s) in self.screens.iter_mut().enumerate() {
            if s.v.shot.is_none() {
                continue;
            }
            let f = s.v.monitor.frame;
            s.v.mouse = Pos2::new((mx - f[0]) as f32, (my - f[1]) as f32);
            if !s.v.bounds().contains(s.v.mouse) {
                s.v.mouse = OFFSCREEN;
            }
            s.v.update_hover();
            s.host.reveal_after_paint(i == mouse_screen, false);
        }
        for i in 0..self.screens.len() {
            self.paint(gpu, i);
        }
        Ok(())
    }

    pub fn screen_at(&self, x: f64, y: f64) -> Option<usize> {
        self.screens.iter().position(|s| {
            let f = s.v.monitor.frame;
            x >= f[0] && x < f[0] + f[2] && y >= f[1] && y < f[1] + f[3]
        })
    }

    /// 遮罩打开时再按快捷键：把焦点给回遮罩
    pub fn refocus(&self) {
        let i = self.active.unwrap_or_else(|| {
            let (x, y) = crate::platform::mouse_location();
            self.screen_at(x, y).unwrap_or(0)
        });
        if let Some(s) = self.screens.get(i) {
            crate::platform::show(&s.host.window, true, false);
        }
    }

    pub fn close(&mut self, gpu: &Gpu) {
        if self.mode.take().is_none() {
            return;
        }
        for s in &mut self.screens {
            s.v.reset();
            // 先画一帧全透明，下次显示时不会闪出这次的画面
            s.host.paint(gpu, true, |_| {});
            crate::platform::park(&s.host.window);
            s.v.shot = None;
            s.release();
        }
        self.active = None;
    }

    pub fn window_event(&mut self, gpu: &Gpu, i: usize, event: &WindowEvent) -> Option<Outcome> {
        let s = &mut self.screens[i];
        s.host.on_event(gpu, event);
        match event {
            WindowEvent::RedrawRequested => self.paint(gpu, i),
            WindowEvent::CursorMoved { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::KeyboardInput { .. }
            | WindowEvent::CursorLeft { .. }
            | WindowEvent::Ime(_)
            | WindowEvent::ModifiersChanged(_) => {
                s.host.window.request_redraw();
                None
            }
            _ => None,
        }
    }

    pub fn paint(&mut self, gpu: &Gpu, i: usize) -> Option<Outcome> {
        let mode = self.mode?;
        let active = self.active;
        let s = &mut self.screens[i];
        s.v.shot.as_ref()?;
        for id in s.v.freed.drain(..) {
            s.host.free_texture(id);
        }
        s.v.pressed = false;
        s.v.deactivate = false;
        let Screen { host, v } = s;
        if let Painted::Skipped = host.paint(gpu, false, |ctx| v.ui(ctx, mode, active, i)) {
            return None;
        }
        if v.tool == Some(Tool::Mosaic) && v.mosaic.is_none() {
            v.make_mosaic(gpu, host);
            host.window.request_redraw();
        }
        if v.deactivate {
            self.active = None;
            for o in &mut self.screens {
                o.host.window.request_redraw();
            }
        } else if v.pressed && self.active != Some(i) {
            self.active = Some(i);
            for (j, o) in self.screens.iter_mut().enumerate() {
                if j != i && o.v.shot.is_some() {
                    o.v.reset();
                    o.host.window.request_redraw();
                }
            }
            crate::platform::show(&self.screens[i].host.window, true, false);
        }
        let Screen { host, v } = &mut self.screens[i];
        let req = v.request.take()?;
        Some(match req {
            Request::Close => Outcome::Close,
            Request::Color(hex) => Outcome::Color(hex),
            Request::Copy => Outcome::Copy(v.export(gpu, host)?),
            Request::Save => Outcome::Save(v.export(gpu, host)?),
            Request::Pin => {
                let img = v.export(gpu, host)?;
                Outcome::Pin(img, v.global(v.selection?))
            }
            Request::Start => Outcome::Picked(v.global(v.selection?), v.monitor.clone()),
        })
    }
}

fn make_window(el: &ActiveEventLoop, m: &MonitorInfo) -> Result<Window, String> {
    let attrs = Window::default_attributes()
        .with_title("截图")
        .with_decorations(false)
        .with_resizable(false)
        .with_visible(false)
        .with_transparent(true)
        .with_position(winit::dpi::LogicalPosition::new(m.frame[0], m.frame[1]))
        .with_inner_size(winit::dpi::LogicalSize::new(m.frame[2], m.frame[3]));
    el.create_window(attrs).map_err(|e| e.to_string())
}


impl View {
    fn bounds(&self) -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(self.monitor.frame[2] as f32, self.monitor.frame[3] as f32))
    }

    /// 物理像素和点的比例
    fn scale(&self) -> f32 {
        match &self.shot {
            Some(s) => s.width as f32 / self.monitor.frame[2] as f32,
            None => self.monitor.scale as f32,
        }
    }

    fn global(&self, r: Rect) -> [f64; 4] {
        let f = self.monitor.frame;
        [f[0] + r.min.x as f64, f[1] + r.min.y as f64, r.width() as f64, r.height() as f64]
    }

    fn release_textures(&mut self) {
        if let Some((_, id)) = self.texture.take() {
            self.freed.push(id);
        }
        if let Some((_, m)) = self.mosaic.take() {
            self.freed.push(m.texture);
        }
    }

    fn reset(&mut self) {
        self.commit_text();
        self.phase = Phase::Idle;
        self.drag = Drag::None;
        self.selection = None;
        self.annotations.clear();
        self.current = None;
        self.tool = None;
        self.hover = None;
        self.text = None;
        self.request = None;
        self.mouse = OFFSCREEN;
    }

    fn update_hover(&mut self) {
        if self.phase != Phase::Idle {
            return;
        }
        let p = self.mouse;
        let b = self.bounds();
        if !b.contains(p) {
            return;
        }
        self.hover = Some(self.window_rects.iter().copied().find(|r| r.contains(p)).unwrap_or(b));
    }

    fn snap(&self, r: Rect) -> Rect {
        let s = self.scale();
        let f = |v: f32| (v * s).round() / s;
        Rect::from_min_max(Pos2::new(f(r.min.x), f(r.min.y)), Pos2::new(f(r.max.x), f(r.max.y))).intersect(self.bounds())
    }

    fn make_mosaic(&mut self, gpu: &Gpu, host: &mut Host) {
        let Some(shot) = &self.shot else { return };
        let scale = self.scale();
        let block = (9.0 * scale).round() as u32;
        let (cols, rows, rgba, offset) = crate::annot::pixelate(shot, block);
        let tex = gpu.upload_texture("mosaic", cols, rows, false, &rgba, cols * 4);
        let id = host.register_texture(gpu, &tex, true);
        let block_pt = block as f32 / scale;
        let map = MosaicMap {
            texture: id,
            scale: Vec2::new(1.0 / (cols as f32 * block_pt), 1.0 / (rows as f32 * block_pt)),
            offset: Vec2::new(0.0, offset as f32 / scale),
        };
        self.mosaic = Some((tex, map));
    }

    fn mosaic_map(&self) -> Option<MosaicMap> {
        self.mosaic.as_ref().map(|(_, m)| *m)
    }

    // MARK: 工具栏

    fn bar_items(mode: Mode) -> Vec<BarItem> {
        match mode {
            Mode::Edit => {
                let mut v: Vec<BarItem> = Tool::ALL.iter().map(|t| BarItem::Tool(*t)).collect();
                v.push(BarItem::Separator);
                v.extend((0..PALETTE.len()).map(BarItem::Color));
                v.extend([
                    BarItem::Separator,
                    BarItem::Undo,
                    BarItem::Separator,
                    BarItem::Pin,
                    BarItem::Save,
                    BarItem::Cancel,
                    BarItem::Copy,
                ]);
                v
            }
            Mode::Pick => vec![BarItem::Cancel, BarItem::Start],
        }
    }

    /// 工具栏各项的位置；不显示时返回 None
    fn toolbar(&self, ctx: &egui::Context, mode: Mode) -> Option<(Rect, Vec<(BarItem, Rect)>)> {
        if self.phase != Phase::Selected || self.drag != Drag::None {
            return None;
        }
        let sel = self.selection?;
        let (height, pad) = (40.0, 5.0);
        let items = Self::bar_items(mode);
        let start_w = ctx
            .fonts_mut(|f| f.layout_no_wrap(START_TITLE.into(), crate::fonts::semibold(13.0), Color32::WHITE).size().x)
            + 28.0;
        let mut x = pad;
        let mut frames = Vec::new();
        for item in items {
            let w = match item {
                BarItem::Separator => 11.0,
                BarItem::Color(_) => 24.0,
                BarItem::Start => start_w,
                _ => 34.0,
            };
            frames.push((item, Rect::from_min_size(Pos2::new(x, pad), Vec2::new(w, height - pad * 2.0))));
            x += w;
        }
        let size = Vec2::new(x + pad, height);
        let b = self.bounds();
        let mut bx = sel.max.x - size.x;
        bx = bx.max(6.0).min(b.width() - size.x - 6.0);
        let mut by = sel.max.y + 8.0;
        if by + size.y > b.height() - 6.0 {
            by = sel.min.y - 8.0 - size.y;
            if by < 6.0 {
                by = sel.max.y - 8.0 - size.y;
            }
        }
        let origin = Vec2::new(bx.round(), by.round());
        let rect = Rect::from_min_size(origin.to_pos2(), size);
        Some((rect, frames.into_iter().map(|(i, r)| (i, r.translate(origin))).collect()))
    }

    fn is_enabled(&self, item: BarItem) -> bool {
        item != BarItem::Undo || !self.annotations.is_empty()
    }

    fn is_selected(&self, item: BarItem) -> bool {
        match item {
            BarItem::Tool(t) => self.tool == Some(t),
            BarItem::Color(i) => i == self.color,
            _ => false,
        }
    }

    fn perform(&mut self, item: BarItem) {
        self.commit_text();
        match item {
            BarItem::Tool(t) => self.tool = if self.tool == Some(t) { None } else { Some(t) },
            BarItem::Color(i) => self.color = i,
            BarItem::Undo => {
                self.annotations.pop();
            }
            BarItem::Cancel => self.request = Some(Request::Close),
            BarItem::Copy => self.request = Some(Request::Copy),
            BarItem::Save => self.request = Some(Request::Save),
            BarItem::Pin => self.request = Some(Request::Pin),
            BarItem::Start => self.request = Some(Request::Start),
            BarItem::Separator => {}
        }
    }

    fn primary_action(&mut self, mode: Mode) {
        if self.phase != Phase::Selected {
            // 尚未框选时回车：选中当前悬停的窗口或屏幕
            if let Some(h) = self.hover {
                self.pressed = true;
                self.selection = Some(self.snap(h));
                self.phase = Phase::Selected;
                self.hover = None;
            }
            return;
        }
        self.perform(if mode == Mode::Edit { BarItem::Copy } else { BarItem::Start });
    }

    // MARK: 鼠标

    fn handle_points(r: Rect) -> [(Handle, Pos2); 8] {
        [
            (Handle::N, Pos2::new(r.center().x, r.min.y)),
            (Handle::S, Pos2::new(r.center().x, r.max.y)),
            (Handle::E, Pos2::new(r.max.x, r.center().y)),
            (Handle::W, Pos2::new(r.min.x, r.center().y)),
            (Handle::NE, Pos2::new(r.max.x, r.min.y)),
            (Handle::NW, r.min),
            (Handle::SE, r.max),
            (Handle::SW, Pos2::new(r.min.x, r.max.y)),
        ]
    }

    fn handle_at(p: Pos2, r: Rect) -> Option<Handle> {
        for (h, c) in Self::handle_points(r) {
            if (p.x - c.x).abs() <= 6.0 && (p.y - c.y).abs() <= 6.0 {
                return Some(h);
            }
        }
        // 边线本身也可以拖动
        let tol = 4.0;
        let inside_y = p.y > r.min.y && p.y < r.max.y;
        let inside_x = p.x > r.min.x && p.x < r.max.x;
        if (p.x - r.min.x).abs() <= tol && inside_y {
            return Some(Handle::W);
        }
        if (p.x - r.max.x).abs() <= tol && inside_y {
            return Some(Handle::E);
        }
        if (p.y - r.max.y).abs() <= tol && inside_x {
            return Some(Handle::S);
        }
        if (p.y - r.min.y).abs() <= tol && inside_x {
            return Some(Handle::N);
        }
        None
    }

    fn resized(&self, r: Rect, h: Handle, p: Pos2) -> Rect {
        let (mut x0, mut x1, mut y0, mut y1) = (r.min.x, r.max.x, r.min.y, r.max.y);
        match h {
            Handle::N => y0 = p.y,
            Handle::S => y1 = p.y,
            Handle::E => x1 = p.x,
            Handle::W => x0 = p.x,
            Handle::NE => {
                x1 = p.x;
                y0 = p.y
            }
            Handle::NW => {
                x0 = p.x;
                y0 = p.y
            }
            Handle::SE => {
                x1 = p.x;
                y1 = p.y
            }
            Handle::SW => {
                x0 = p.x;
                y1 = p.y
            }
        }
        Rect::from_two_pos(Pos2::new(x0, y0), Pos2::new(x1, y1)).intersect(self.bounds())
    }

    fn on_down(&mut self, ctx: &egui::Context, p: Pos2, mode: Mode, toolbar: &Option<(Rect, Vec<(BarItem, Rect)>)>) {
        self.mouse = p;
        if let Some((rect, items)) = toolbar
            && rect.contains(p)
        {
            if let Some((item, _)) = items.iter().find(|(i, r)| *i != BarItem::Separator && r.contains(p))
                && self.is_enabled(*item)
            {
                self.perform(*item);
            }
            return;
        }
        if let Some(t) = &self.text {
            let r = Rect::from_min_size(t.pos, Vec2::new(Self::text_width(ctx, t) + 20.0, 30.0));
            if r.contains(p) {
                return;
            }
        }
        self.commit_text();
        self.pressed = true;

        let now = Instant::now();
        let double = self
            .last_press
            .is_some_and(|(t, q)| now.duration_since(t) < Duration::from_millis(500) && q.distance(p) < 5.0);
        self.last_press = Some((now, p));
        if double
            && self.phase == Phase::Selected
            && self.selection.is_some_and(|s| s.contains(p))
            && matches!(self.tool, None | Some(Tool::Text))
        {
            self.last_press = None;
            self.primary_action(mode);
            return;
        }

        match self.phase {
            Phase::Idle | Phase::Creating(_) => {
                self.phase = Phase::Creating(p);
                self.selection = None;
            }
            Phase::Selected => {
                let Some(sel) = self.selection else { return };
                if let Some(h) = Self::handle_at(p, sel) {
                    self.drag = Drag::Resize(h, sel);
                } else if let Some(tool) = self.tool.filter(|_| sel.contains(p)) {
                    if tool == Tool::Text {
                        self.begin_text(p);
                    } else {
                        self.current = Some(Annotation::new(tool, PALETTE[self.color], p));
                        self.drag = Drag::Annotate;
                    }
                } else if sel.contains(p) {
                    self.drag = Drag::Move(p, sel);
                } else if self.annotations.is_empty() && self.tool.is_none() {
                    self.phase = Phase::Creating(p);
                    self.selection = None;
                }
            }
        }
    }

    fn on_move(&mut self, p: Pos2, active: Option<usize>, me: usize) {
        self.mouse = p;
        match self.phase {
            Phase::Idle => {
                if active.is_some_and(|a| a != me) {
                    self.hover = None;
                } else {
                    self.update_hover();
                }
            }
            Phase::Creating(start) => {
                let r = Rect::from_two_pos(start, p);
                self.selection = (r.width() >= 2.0 || r.height() >= 2.0).then(|| self.snap(r));
            }
            Phase::Selected => match self.drag {
                Drag::Move(start, orig) => {
                    let b = self.bounds();
                    let mut r = orig.translate(p - start);
                    let dx = r.min.x.max(0.0).min(b.width() - r.width()) - r.min.x;
                    let dy = r.min.y.max(0.0).min(b.height() - r.height()) - r.min.y;
                    r = r.translate(Vec2::new(dx, dy));
                    self.selection = Some(self.snap(r));
                }
                Drag::Resize(h, orig) => self.selection = Some(self.snap(self.resized(orig, h, p))),
                Drag::Annotate => {
                    let shift = self.shift;
                    if let Some(a) = &mut self.current {
                        if matches!(a.tool, Tool::Pen | Tool::Mosaic) {
                            a.points.push(p);
                        } else {
                            let end = if shift { constrained(a.points[0], p, a.tool) } else { p };
                            a.points = vec![a.points[0], end];
                        }
                    }
                }
                Drag::None => {}
            },
        }
    }

    fn on_up(&mut self, p: Pos2) {
        self.mouse = p;
        match self.phase {
            Phase::Creating(_) => {
                if self.selection.is_none_or(|s| s.width() < 3.0 || s.height() < 3.0) {
                    self.selection = self.hover.map(|h| self.snap(h));
                }
                if self.selection.is_some() {
                    self.phase = Phase::Selected;
                    self.hover = None;
                } else {
                    self.phase = Phase::Idle;
                }
            }
            Phase::Selected => {
                if self.drag == Drag::Annotate
                    && let Some(a) = self.current.take()
                    && a.is_meaningful()
                {
                    self.annotations.push(a);
                }
                self.current = None;
            }
            Phase::Idle => {}
        }
        self.drag = Drag::None;
    }

    /// 返回是否需要关闭遮罩
    fn on_right(&mut self) -> bool {
        if self.phase == Phase::Idle {
            return true;
        }
        self.reset();
        false
    }

    fn cursor(&self, toolbar: &Option<(Rect, Vec<(BarItem, Rect)>)>) -> CursorIcon {
        let p = self.mouse;
        if let Some((r, _)) = toolbar
            && r.contains(p)
        {
            return CursorIcon::Default;
        }
        if let Drag::Move(..) = self.drag {
            return CursorIcon::Grabbing;
        }
        let (Phase::Selected, Some(sel)) = (self.phase, self.selection) else { return CursorIcon::Crosshair };
        if let Some(h) = Self::handle_at(p, sel) {
            return match h {
                Handle::E | Handle::W => CursorIcon::ResizeHorizontal,
                Handle::N | Handle::S => CursorIcon::ResizeVertical,
                _ => CursorIcon::Crosshair,
            };
        }
        if sel.contains(p) {
            return match self.tool {
                Some(Tool::Text) => CursorIcon::Text,
                Some(_) => CursorIcon::Crosshair,
                None => CursorIcon::Grab,
            };
        }
        CursorIcon::Default
    }

    // MARK: 键盘

    fn on_key(&mut self, key: Key, m: egui::Modifiers, mode: Mode) {
        let cmd = m.mac_cmd || m.command;
        match key {
            Key::Escape => {
                self.request = Some(Request::Close);
                return;
            }
            Key::Enter => {
                self.primary_action(mode);
                return;
            }
            Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown => {
                self.nudge(key, m.shift);
                return;
            }
            _ => {}
        }
        if cmd {
            match key {
                Key::Z => self.perform(BarItem::Undo),
                Key::C => {
                    if self.phase == Phase::Selected {
                        self.primary_action(mode)
                    } else {
                        self.copy_color()
                    }
                }
                Key::S => {
                    if self.phase == Phase::Selected && mode == Mode::Edit {
                        self.perform(BarItem::Save)
                    }
                }
                Key::W | Key::Q => self.request = Some(Request::Close),
                _ => {}
            }
            return;
        }
        if self.phase != Phase::Selected || mode != Mode::Edit {
            if key == Key::C {
                self.copy_color();
            }
            return;
        }
        let digits = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6];
        if let Some(n) = digits.iter().position(|k| *k == key) {
            self.perform(BarItem::Tool(Tool::ALL[n]));
        } else if key == Key::P {
            self.perform(BarItem::Pin);
        }
    }

    /// 方向键微调选区位置，按住 Shift 调整大小
    fn nudge(&mut self, key: Key, shift: bool) {
        let (Phase::Selected, Some(mut r)) = (self.phase, self.selection) else { return };
        if !self.annotations.is_empty() {
            return;
        }
        let step = 1.0 / self.scale();
        let (dx, dy) = match key {
            Key::ArrowLeft => (-step, 0.0),
            Key::ArrowRight => (step, 0.0),
            Key::ArrowUp => (0.0, -step),
            _ => (0.0, step),
        };
        if shift {
            r.max.x = (r.max.x + dx).max(r.min.x + step);
            r.max.y = (r.max.y + dy).max(r.min.y + step);
        } else {
            r = r.translate(Vec2::new(dx, dy));
        }
        self.selection = Some(self.snap(r));
    }

    fn pixel_at(&self, p: Pos2) -> Option<(u32, u32)> {
        let s = self.scale();
        let (x, y) = ((p.x * s).floor(), (p.y * s).floor());
        let shot = self.shot.as_ref()?;
        (x >= 0.0 && y >= 0.0 && (x as u32) < shot.width && (y as u32) < shot.height).then_some((x as u32, y as u32))
    }

    fn hex_at(&self, p: Pos2) -> Option<String> {
        let (x, y) = self.pixel_at(p)?;
        let c = self.shot.as_ref()?.pixel_srgb(x, y)?;
        Some(format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]))
    }

    fn copy_color(&mut self) {
        if let Some(hex) = self.hex_at(self.mouse) {
            self.request = Some(Request::Color(hex));
        }
    }

    // MARK: 文字

    fn begin_text(&mut self, p: Pos2) {
        let line_h = TEXT_LINE_HEIGHT;
        self.text = Some(TextInput {
            pos: Pos2::new(p.x, p.y - line_h / 2.0),
            text: String::new(),
            color: PALETTE[self.color],
            focused_once: false,
        });
    }

    fn text_width(ctx: &egui::Context, t: &TextInput) -> f32 {
        ctx.fonts_mut(|f| f.layout_no_wrap(t.text.clone(), crate::annot::text_font(), t.color).size().x)
    }

    fn commit_text(&mut self) {
        let Some(t) = self.text.take() else { return };
        if !t.text.is_empty() {
            let mut a = Annotation::new(Tool::Text, t.color, t.pos);
            a.text = t.text;
            self.annotations.push(a);
        }
    }

    // MARK: 导出

    fn annotation_shapes(&self, ctx: &egui::Context, include_current: bool) -> Vec<Shape> {
        let ppp = ctx.pixels_per_point();
        let mosaic = self.mosaic_map();
        let mut out = Vec::new();
        ctx.fonts_mut(|f| {
            for a in self.annotations.iter().chain(if include_current { self.current.as_ref() } else { None }) {
                a.shapes(f, ppp, mosaic, &mut out);
            }
        });
        out
    }

    fn export(&mut self, gpu: &Gpu, host: &mut Host) -> Option<Image> {
        let sel = self.selection?;
        let shot = self.shot.as_ref()?;
        let s = self.scale();
        let x0 = (sel.min.x * s).round() as u32;
        let y0 = (sel.min.y * s).round() as u32;
        let x1 = (sel.max.x * s).round() as u32;
        let y1 = (sel.max.y * s).round() as u32;
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        if self.annotations.is_empty() {
            return Some(shot.crop(x0, y0, x1, y1));
        }
        let (_, tex) = self.texture.as_ref()?;
        let ctx = host.ctx.clone();
        let mut shapes = vec![egui::epaint::ClippedShape {
            clip_rect: Rect::EVERYTHING,
            shape: Shape::image(*tex, self.bounds(), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE),
            transform_after_tessellation: Default::default(),
        }];
        for sh in self.annotation_shapes(&ctx, false) {
            shapes.push(egui::epaint::ClippedShape { clip_rect: sel, shape: sh, transform_after_tessellation: Default::default() });
        }
        let rgba = host.render_image(gpu, shapes, Pos2::new(x0 as f32 / s, y0 as f32 / s), [x1 - x0, y1 - y0], s);
        Some(Image { width: x1 - x0, height: y1 - y0, rgba, cs: shot.color_space() })
    }
}

const TEXT_LINE_HEIGHT: f32 = 28.0;
const UV_ALL: Rect = Rect { min: Pos2::ZERO, max: Pos2::new(1.0, 1.0) };

fn gray(v: f32, a: f32) -> Color32 {
    let g = (v * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(g, g, g, (a * 255.0).round() as u8)
}

fn rgb(r: f32, g: f32, b: f32) -> Color32 {
    Color32::from_rgb((r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8)
}

impl View {
    fn ui(&mut self, ctx: &egui::Context, mode: Mode, active: Option<usize>, me: usize) {
        let Some((_, tex)) = self.texture else { return };
        let (events, mods) = ctx.input(|i| (i.events.clone(), i.modifiers));
        self.shift = mods.shift;
        let editing = self.text.is_some();
        for ev in events {
            match ev {
                egui::Event::PointerMoved(p) => self.on_move(p, active, me),
                egui::Event::PointerGone => {
                    if self.drag == Drag::None && !matches!(self.phase, Phase::Creating(_)) {
                        self.mouse = OFFSCREEN;
                    }
                }
                egui::Event::PointerButton { pos, button, pressed, modifiers } => {
                    self.shift = modifiers.shift;
                    match (button, pressed) {
                        (egui::PointerButton::Primary, true) => {
                            let tb = self.toolbar(ctx, mode);
                            self.on_down(ctx, pos, mode, &tb);
                        }
                        (egui::PointerButton::Primary, false) => self.on_up(pos),
                        (egui::PointerButton::Secondary, true) => {
                            if self.on_right() {
                                self.request = Some(Request::Close);
                            } else {
                                self.deactivate = true;
                                self.mouse = pos;
                                self.update_hover();
                            }
                        }
                        _ => {}
                    }
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } if !editing => self.on_key(key, modifiers, mode),
                _ => {}
            }
        }
        let painter = ctx.layer_painter(egui::LayerId::background());
        let b = self.bounds();
        painter.image(tex, b, UV_ALL, Color32::WHITE);

        if let Some(sel) = self.selection
            && (!self.annotations.is_empty() || self.current.is_some())
        {
            let clipped = painter.with_clip_rect(sel);
            for s in self.annotation_shapes(ctx, true) {
                clipped.add(s);
            }
        }

        // 选区外变暗
        let dim = Color32::from_black_alpha(107);
        let is_active = active.is_none_or(|a| a == me);
        match self.selection.or(self.hover.filter(|_| is_active)) {
            Some(f) => {
                painter.rect_filled(Rect::from_min_max(b.min, Pos2::new(b.max.x, f.min.y)), 0, dim);
                painter.rect_filled(Rect::from_min_max(Pos2::new(b.min.x, f.max.y), b.max), 0, dim);
                painter.rect_filled(Rect::from_min_max(Pos2::new(b.min.x, f.min.y), Pos2::new(f.min.x, f.max.y)), 0, dim);
                painter.rect_filled(Rect::from_min_max(Pos2::new(f.max.x, f.min.y), Pos2::new(b.max.x, f.max.y)), 0, dim);
            }
            None => {
                painter.rect_filled(b, 0, dim);
            }
        }

        if let Some(sel) = self.selection {
            painter.rect_stroke(sel, 0, Stroke::new(1.5, ACCENT), StrokeKind::Outside);
            if self.phase == Phase::Selected
                && self.drag == Drag::None
                && (self.tool.is_none() || self.annotations.is_empty())
            {
                for (_, c) in Self::handle_points(sel) {
                    let r = Rect::from_center_size(c, Vec2::splat(7.0));
                    painter.rect(r, 0, Color32::WHITE, Stroke::new(1.0, ACCENT), StrokeKind::Middle);
                }
            }
            self.draw_size_label(&painter, sel);
        } else if let Some(h) = self.hover
            && is_active
        {
            painter.rect_stroke(h, 0, Stroke::new(3.0, ACCENT), StrokeKind::Inside);
        }

        self.text_input(ctx);

        let toolbar = self.toolbar(ctx, mode);
        if let Some(tb) = &toolbar {
            self.draw_toolbar(ctx, tb);
        } else {
            self.tip = None;
        }

        let show_loupe = match self.phase {
            Phase::Idle => is_active,
            Phase::Creating(_) => true,
            Phase::Selected => matches!(self.drag, Drag::Resize(..)),
        };
        if show_loupe && b.contains(self.mouse) {
            self.draw_loupe(ctx, tex);
        }
        ctx.set_cursor_icon(self.cursor(&toolbar));
    }

    fn draw_size_label(&self, painter: &egui::Painter, sel: Rect) {
        let s = self.scale();
        let text = format!("{} × {}", (sel.width() * s).round() as i64, (sel.height() * s).round() as i64);
        let galley = painter.layout_no_wrap(text, crate::fonts::medium(11.5), Color32::WHITE);
        let size = galley.size() + Vec2::new(12.0, 6.0);
        let mut y = sel.min.y - 5.0 - size.y;
        if y < 0.0 {
            y = sel.min.y + 5.0;
        }
        let rect = Rect::from_min_size(Pos2::new(sel.min.x.max(2.0), y), size);
        painter.rect_filled(rect, 4, gray(0.08, 0.85));
        painter.galley(rect.min + Vec2::new(6.0, 3.0), galley, Color32::WHITE);
    }

    fn text_input(&mut self, ctx: &egui::Context) {
        let Some(t) = &mut self.text else { return };
        let width = Self::text_width(ctx, t).max(20.0) + 20.0;
        let mut done: Option<bool> = None;
        egui::Area::new(egui::Id::new("text-input")).fixed_pos(t.pos).order(egui::Order::Foreground).show(ctx, |ui| {
            ui.visuals_mut().text_cursor.stroke = Stroke::new(2.0, t.color);
            ui.visuals_mut().selection.bg_fill = t.color.gamma_multiply(0.35);
            let edit = egui::TextEdit::singleline(&mut t.text)
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::ZERO)
                .font(crate::annot::text_font())
                .text_color(t.color)
                .desired_width(width.max(40.0));
            let r = ui.add(edit);
            if !t.focused_once {
                r.request_focus();
                t.focused_once = true;
            } else if r.lost_focus() {
                done = Some(!ui.input(|i| i.key_pressed(Key::Escape)));
            }
        });
        match done {
            Some(true) => self.commit_text(),
            Some(false) => self.text = None,
            None => {}
        }
    }

    fn draw_toolbar(&mut self, ctx: &egui::Context, (rect, items): &(Rect, Vec<(BarItem, Rect)>)) {
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("toolbar")));
        p.rect(rect.shrink(0.5), 9, gray(0.11, 0.96), Stroke::new(1.0, gray(1.0, 0.12)), StrokeKind::Middle);
        let hover = items
            .iter()
            .find(|(i, r)| *i != BarItem::Separator && r.contains(self.mouse))
            .map(|(i, _)| *i);
        for (item, f) in items {
            let (item, f) = (*item, *f);
            let enabled = self.is_enabled(item);
            let selected = self.is_selected(item);
            match item {
                BarItem::Separator => {
                    p.rect_filled(
                        Rect::from_min_size(Pos2::new(f.center().x - 0.5, f.min.y + 6.0), Vec2::new(1.0, f.height() - 12.0)),
                        0,
                        gray(1.0, 0.14),
                    );
                }
                BarItem::Color(ci) => {
                    if selected {
                        p.circle_stroke(f.center(), 10.0, Stroke::new(1.5, Color32::WHITE));
                    }
                    p.circle_filled(f.center(), 7.0, PALETTE[ci]);
                }
                BarItem::Start => {
                    let fill = if hover == Some(item) { ACCENT.lerp_to_gamma(Color32::WHITE, 0.15) } else { ACCENT };
                    p.rect_filled(f.shrink2(Vec2::new(3.0, 1.0)), 6, fill);
                    p.text(f.center(), Align2::CENTER_CENTER, START_TITLE, crate::fonts::semibold(13.0), Color32::WHITE);
                }
                _ => {
                    if selected || (hover == Some(item) && enabled) {
                        let bg = if selected { ACCENT.gamma_multiply(0.28) } else { gray(1.0, 0.1) };
                        p.rect_filled(f.shrink2(Vec2::new(2.0, 0.0)), 6, bg);
                    }
                    let mut color = gray(0.92, 1.0);
                    if item == BarItem::Copy {
                        color = rgb(0.30, 0.85, 0.45);
                    }
                    if selected {
                        color = rgb(0.45, 0.72, 1.0);
                    }
                    if !enabled {
                        color = gray(1.0, 0.3);
                    }
                    if let Some(name) = item.symbol() {
                        crate::icons::draw(&p, name, if item == BarItem::Copy { 16.0 } else { 15.0 }, f.center(), color);
                    }
                }
            }
        }

        // 悬停一会儿后显示说明
        let now = Instant::now();
        self.tip = match (hover, self.tip) {
            (Some(h), Some((t, since))) if t == h => Some((t, since)),
            (Some(h), _) => Some((h, now)),
            (None, _) => None,
        };
        if let Some((item, since)) = self.tip
            && let Some(tip) = item.tip()
        {
            let wait = Duration::from_millis(700);
            let elapsed = now.duration_since(since);
            if elapsed >= wait {
                let galley = p.layout_no_wrap(tip.into(), crate::fonts::regular(12.0), gray(0.1, 1.0));
                let size = galley.size() + Vec2::new(12.0, 6.0);
                let b = self.bounds();
                let mut pos = self.mouse + Vec2::new(4.0, 22.0);
                pos.x = pos.x.min(b.max.x - size.x - 4.0);
                if pos.y + size.y > b.max.y - 4.0 {
                    pos.y = self.mouse.y - 8.0 - size.y;
                }
                let r = Rect::from_min_size(pos, size);
                let tp = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("tip")));
                tp.add(egui::epaint::Shadow { offset: [0, 1], blur: 4, spread: 0, color: Color32::from_black_alpha(60) }.as_shape(r, 4));
                tp.rect(r, 4, gray(0.96, 1.0), Stroke::new(0.5, gray(0.0, 0.2)), StrokeKind::Inside);
                tp.galley(r.min + Vec2::new(6.0, 3.0), galley, gray(0.1, 1.0));
            } else {
                ctx.request_repaint_after(wait - elapsed);
            }
        }
    }

    /// 放大镜：显示光标附近像素、坐标和颜色
    fn draw_loupe(&self, ctx: &egui::Context, tex: egui::TextureId) {
        let Some(shot) = &self.shot else { return };
        let Some((px, py)) = self.pixel_at(self.mouse) else { return };
        let n = 21i64;
        let cell = 6.0f32;
        let size = n as f32 * cell;
        let half = n / 2;
        let info_h = 40.0;
        let b = self.bounds();
        let m = self.mouse;
        let mut ox = m.x + 22.0;
        if ox + size > b.width() - 4.0 {
            ox = m.x - 22.0 - size;
        }
        let mut oy = m.y + 22.0;
        if oy + size + info_h > b.height() - 4.0 {
            oy = m.y - 22.0 - size - info_h;
        }
        let loupe = Rect::from_min_size(Pos2::new(ox, oy), Vec2::splat(size));
        let info = Rect::from_min_size(Pos2::new(ox, oy + size), Vec2::new(size, info_h));
        let all = loupe.union(info);
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("loupe")));
        p.add(egui::epaint::Shadow { offset: [0, 2], blur: 8, spread: 0, color: Color32::from_black_alpha(128) }.as_shape(all, 0));
        p.rect_filled(all, 0, gray(0.1, 1.0));

        let (w, h) = (shot.width as i64, shot.height as i64);
        let (wx0, wy0) = (px as i64 - half, py as i64 - half);
        let (gx0, gy0) = (wx0.max(0), wy0.max(0));
        let (gx1, gy1) = ((wx0 + n).min(w), (wy0 + n).min(h));
        if gx1 > gx0 && gy1 > gy0 {
            let dst = Rect::from_min_size(
                Pos2::new(loupe.min.x + (gx0 - wx0) as f32 * cell, loupe.min.y + (gy0 - wy0) as f32 * cell),
                Vec2::new((gx1 - gx0) as f32 * cell, (gy1 - gy0) as f32 * cell),
            );
            let uv = Rect::from_min_max(
                Pos2::new(gx0 as f32 / w as f32, gy0 as f32 / h as f32),
                Pos2::new(gx1 as f32 / w as f32, gy1 as f32 / h as f32),
            );
            p.with_clip_rect(loupe).image(tex, dst, uv, Color32::WHITE);
        }
        // 中心十字
        let band = ACCENT.gamma_multiply(0.35);
        let c = loupe.center();
        p.rect_filled(Rect::from_min_size(Pos2::new(loupe.min.x, c.y - cell / 2.0), Vec2::new(size, cell)), 0, band);
        p.rect_filled(Rect::from_min_size(Pos2::new(c.x - cell / 2.0, loupe.min.y), Vec2::new(cell, size)), 0, band);
        p.rect_stroke(Rect::from_center_size(c, Vec2::splat(cell)), 0, Stroke::new(1.0, Color32::WHITE), StrokeKind::Middle);
        p.rect_stroke(all.shrink(0.5), 0, Stroke::new(1.0, gray(1.0, 0.8)), StrokeKind::Middle);

        let text_color = gray(0.92, 1.0);
        let font = crate::fonts::regular(10.5);
        p.text(info.min + Vec2::new(8.0, 5.0), Align2::LEFT_TOP, format!("{px}, {py}"), font.clone(), text_color);
        if let (Some(raw), Some(hex)) = (shot.pixel(px, py), self.hex_at(self.mouse)) {
            let sw = Rect::from_min_size(info.min + Vec2::new(8.0, 23.0), Vec2::splat(10.0));
            p.rect(sw, 0, Color32::from_rgb(raw[0], raw[1], raw[2]), Stroke::new(1.0, gray(1.0, 0.6)), StrokeKind::Middle);
            p.text(info.min + Vec2::new(24.0, 21.0), Align2::LEFT_TOP, format!("{hex}  按 C 复制"), font, text_color);
        }
    }
}
