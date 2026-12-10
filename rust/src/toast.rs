//! 屏幕底部的提示气泡

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Color32, CornerRadius, Rect, Vec2};
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::gfx::{Gpu, Host};

const SHOW: Duration = Duration::from_millis(1400);
const FADE: Duration = Duration::from_millis(250);

pub struct Toast {
    pub host: Host,
    text: String,
    shown_at: Option<Instant>,
}

impl Toast {
    pub fn new(el: &ActiveEventLoop, gpu: &Gpu) -> Toast {
        let attrs = Window::default_attributes()
            .with_title("提示")
            .with_decorations(false)
            .with_resizable(false)
            .with_transparent(true)
            .with_visible(false)
            .with_inner_size(LogicalSize::new(200.0, 36.0));
        let window = Arc::new(el.create_window(attrs).expect("创建提示窗口失败"));
        crate::platform::configure(&window, crate::platform::Style::Toast);
        let mut host = Host::new(gpu, window, None);
        // 先放到屏幕上（全透明），之后随时能画；顺便让字体准备好
        crate::platform::park(&host.window);
        host.paint(gpu, true, |_| {});
        Toast { host, text: String::new(), shown_at: None }
    }

    /// `area` 是屏幕可见区域（去掉菜单栏和程序坞），全局坐标（点）
    pub fn show(&mut self, gpu: &Gpu, text: &str, area: [f64; 4]) {
        self.text = text.to_string();
        let width = self
            .host
            .ctx
            .fonts_mut(|f| f.layout_no_wrap(text.to_string(), crate::fonts::medium(13.0), Color32::WHITE).size().x);
        let size = LogicalSize::new((width + 32.0).ceil() as f64, 36.0);
        let x = area[0] + area[2] / 2.0 - size.width / 2.0;
        let y = area[1] + area[3] - 80.0 - size.height;
        let _ = self.host.window.request_inner_size(size);
        self.host.window.set_outer_position(LogicalPosition::new(x, y));
        self.shown_at = Some(Instant::now());
        crate::platform::set_alpha(&self.host.window, 0.0);
        self.host.reveal_after_paint(false, true);
        self.paint(gpu);
    }

    pub fn paint(&mut self, gpu: &Gpu) {
        let text = self.text.clone();
        self.host.paint(gpu, self.shown_at.is_none(), |ctx| {
            let painter = ctx.layer_painter(egui::LayerId::background());
            let rect = ctx.content_rect();
            painter.rect_filled(rect, CornerRadius::same(10), Color32::from_rgba_unmultiplied(26, 26, 26, 235));
            let galley = painter.layout_no_wrap(text.clone(), crate::fonts::medium(13.0), Color32::WHITE);
            let pos = rect.center() - galley.size() / 2.0;
            painter.galley(egui::emath::GuiRounding::round_to_pixels(pos, painter.pixels_per_point()), galley, Color32::WHITE);
            let _ = Rect::from_min_size(pos, Vec2::ZERO);
        });
    }

    /// 返回下一次需要处理的时间
    pub fn tick(&mut self, gpu: &Gpu) -> Option<Instant> {
        let start = self.shown_at?;
        let t = start.elapsed();
        if self.host.is_revealing() {
            return Some(Instant::now() + Duration::from_millis(16));
        }
        if t < SHOW {
            return Some(start + SHOW);
        }
        let k = (t - SHOW).as_secs_f64() / FADE.as_secs_f64();
        if k >= 1.0 {
            self.shown_at = None;
            crate::platform::park(&self.host.window);
            self.paint(gpu);
            return None;
        }
        crate::platform::set_alpha(&self.host.window, 1.0 - k);
        Some(Instant::now() + Duration::from_millis(16))
    }
}
