//! 截图：常驻菜单栏，按快捷键截图。

// Windows 上不弹出控制台窗口
#![cfg_attr(windows, windows_subsystem = "windows")]

// egui 的 Id::new 在这个版本标记为过时，但图层和区域仍然要用它来取固定的名字
#![allow(deprecated)]

mod annot;
mod capture;
mod continuous;
mod finish;
mod gallery;
mod fonts;
mod gfx;
mod hotkeys;
mod icons;
mod log;
mod output;
mod overlay;
mod pin;
mod platform;
mod prefs;
mod settings;
mod stitch;
mod toast;
mod tray;
mod update;

use std::sync::Arc;
use std::time::{Duration, Instant};

use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};

use capture::MonitorInfo;
use gfx::Gpu;
use hotkeys::{Action, Bindings};
use overlay::{Mode, Outcome, Overlay};
use toast::Toast;
use tray::Tray;

enum AppEvent {
    HotKey(u32),
    Menu(String),
    /// 连续截图的一张截好了
    Shot(usize, Result<capture::SendImage, String>),
    /// 查完有没有新版本；`manual` 表示是用户点的菜单
    UpdateChecked { manual: bool, result: Result<Option<update::Release>, String> },
    UpdateDownloaded(Result<update::Staged, String>),
}

/// 稍后执行的操作
#[derive(Clone, Copy, Debug)]
enum Delayed {
    Run(Action),
    /// 调试：画几种标注后保存或钉住
    Script,
    /// 调试：连续截图流程，数字是第几步
    ContScript(u8),
    Settings,
    /// 后台检查新版本
    CheckUpdate,
    /// 调试：检查、下载并安装，中间不弹窗；加 ask 时和点菜单一样
    UpdateScript,
    /// 调试：用命令行给的 .rgba 文件（8 字节宽高 + RGBA）打开拼长图窗口
    StitchScript,
    /// 调试：在拼长图窗口里模拟解锁分界线并拖动，数字是第几步
    StitchDrag(u8),
}

struct App {
    gpu: Option<Gpu>,
    bindings: Bindings,
    tray: Option<Tray>,
    toast: Option<Toast>,
    overlay: Option<Overlay>,
    timers: Vec<(Instant, Delayed)>,
    pins: Vec<pin::Pin>,
    next_pin: u32,
    session: Option<continuous::Session>,
    finishes: Vec<finish::View>,
    settings: Option<settings::Settings>,
    proxy: EventLoopProxy<AppEvent>,
    /// 调试用：启动后自动执行一个动作（`--auto region|full|continuous|script|pin`）
    auto: Option<Delayed>,
    update: update::State,
}

impl App {
    fn init(&mut self, el: &ActiveEventLoop) {
        // 选显卡需要一个窗口，用一个不显示的临时窗口
        let probe = Arc::new(
            el.create_window(Window::default_attributes().with_visible(false).with_decorations(false))
                .expect("创建窗口失败"),
        );
        let (gpu, _surface) = Gpu::new(el.owned_display_handle(), probe);
        self.toast = Some(Toast::new(el, &gpu));
        match Overlay::new(el, &gpu, &monitors(el)) {
            Ok(o) => self.overlay = Some(o),
            Err(e) => log::write(&format!("准备截屏失败：{e}")),
        }
        self.gpu = Some(gpu);

        match Tray::new() {
            Ok(t) => self.tray = Some(t),
            Err(e) => log::write(&format!("创建菜单栏图标失败：{e}")),
        }
        self.bindings.reload();
        if let Some(msg) = self.bindings.failure_message() {
            self.toast(&msg);
        }
        if platform::has_permission() {
            capture::warm_up();
        } else {
            platform::request_permission();
        }
        log::write(&format!("启动完成，版本 {}，开发版={}", update::Version::current(), prefs::is_dev()));
        if !prefs::is_dev() {
            self.timers.push((Instant::now() + update::FIRST_CHECK, Delayed::CheckUpdate));
        }
        if let Some(a) = self.auto {
            self.timers.push((Instant::now() + Duration::from_millis(1000), a));
        }
    }

    fn toast(&mut self, text: &str) {
        let (x, y) = platform::mouse_location();
        let area = self
            .overlay
            .as_ref()
            .and_then(|o| o.screen_at(x, y).map(|i| o.screens[i].v.monitor.clone()))
            .and_then(|m| platform::visible_frame(m.id).or(Some(m.frame)))
            .unwrap_or([0.0, 0.0, 1440.0, 900.0]);
        self.toast_at(text, area);
    }

    fn toast_at(&mut self, text: &str, area: [f64; 4]) {
        let gpu = self.gpu.as_ref().unwrap();
        if let Some(t) = &mut self.toast {
            t.show(gpu, text, area);
        }
    }

    fn run(&mut self, el: &ActiveEventLoop, action: Action) {
        log::write(&format!("快捷键动作 {action:?}"));
        match action {
            Action::Region => self.begin_overlay(el, Mode::Edit),
            Action::FullScreen => self.full_screen(el),
            Action::Continuous => {
                if self.session.as_ref().is_some_and(|s| s.ending.is_none()) {
                    self.end_session(el, continuous::EndMode::Stitch);
                } else if self.session.is_none() {
                    self.begin_overlay(el, Mode::Pick);
                }
            }
            Action::Shoot => self.shoot(),
        }
    }

    fn script(&mut self, el: &ActiveEventLoop) {
        self.begin_overlay(el, Mode::Edit);
        let gpu = self.gpu.as_ref().unwrap();
        if let Some(out) = self.overlay.as_mut().and_then(|o| o.debug_script(gpu)) {
            self.handle_outcome(el, out);
        }
    }

    fn cont_script(&mut self, el: &ActiveEventLoop, step: u8) {
        let next = |app: &mut App, ms: u64| {
            app.timers.push((Instant::now() + Duration::from_millis(ms), Delayed::ContScript(step + 1)));
        };
        match step {
            0 => {
                let Some(m) = self.overlay.as_ref().map(|o| o.screens[0].v.monitor.clone()) else { return };
                let rect = [m.frame[0] + 200.0, m.frame[1] + 150.0, 640.0, 360.0];
                self.start_session(el, rect, m);
                if std::env::args().any(|a| a == "adjust") {
                    // 调试：不截图，模拟把右下角往外拖，看可调整的边框
                    self.timers.push((Instant::now() + Duration::from_millis(1500), Delayed::ContScript(10)));
                    return;
                }
                next(self, 800);
            }
            10 => {
                let gpu = self.gpu.as_ref().unwrap();
                if let Some(s) = &mut self.session {
                    s.debug_drag(gpu, (1, 1), (120.0, 80.0));
                }
            }
            1..=3 => {
                self.shoot();
                next(self, 600);
            }
            4 => {
                let mode = if std::env::args().any(|a| a == "gallery") {
                    continuous::EndMode::Separate
                } else {
                    continuous::EndMode::Stitch
                };
                self.end_session(el, mode);
                if std::env::args().any(|a| a == "save") {
                    next(self, 1500);
                }
            }
            5 => {
                if let Some(f) = self.finishes.first_mut() {
                    f.debug_save();
                }
            }
            _ => {}
        }
    }

    fn stitch_script(&mut self, el: &ActiveEventLoop) {
        let frames: Vec<capture::Image> = std::env::args()
            .filter(|a| a.ends_with(".rgba"))
            .filter_map(|p| std::fs::read(p).ok())
            .filter(|d| d.len() > 8)
            .map(|d| {
                let width = u32::from_le_bytes(d[0..4].try_into().unwrap());
                let height = u32::from_le_bytes(d[4..8].try_into().unwrap());
                capture::Image { width, height, rgba: d[8..].to_vec(), cs: None }
            })
            .collect();
        let Some(monitor) = monitors(el).into_iter().next() else { return };
        if frames.len() < 2 {
            return;
        }
        match finish::Finish::new(el, self.gpu.as_ref().unwrap(), frames, &monitor) {
            Ok(f) => {
                self.finishes.push(finish::View::Stitch(f));
                if std::env::args().any(|a| a == "drag") {
                    self.timers.push((Instant::now() + Duration::from_millis(2000), Delayed::StitchDrag(0)));
                }
            }
            Err(e) => log::write(&format!("打开拼长图窗口失败：{e}")),
        }
    }

    /// 默认：解锁第一条分界线，把下面那张往上推 120 点，再把上面那张往下推 80 点并停住不松手。
    /// 加 scroll 时测锁定状态下的拖动滚动、滚轮和滚动条；加 band 时测台词模式拖字幕框。
    /// 每个要截屏检查的状态都停几秒。
    fn stitch_drag(&mut self, step: u8) {
        use finish::DebugAt;
        let gpu = self.gpu.as_ref().unwrap();
        let Some(f) = self.finishes.first_mut() else { return };
        let scenario = ["scroll", "band"].into_iter().find(|s| std::env::args().any(|a| a == *s)).unwrap_or("seam");
        let ptr = |target, at: (f32, f32), button| Some((target, at, button));
        let (action, wait) = match (scenario, step) {
            ("seam", 0) => (ptr(Some(DebugAt::Seam(0)), (0.0, 0.0), Some(true)), 100),
            ("seam", 1) => (ptr(None, (0.0, 0.0), Some(false)), 2500),
            ("seam", 2) => (ptr(None, (-200.0, 60.0), Some(true)), 50),
            ("seam", 3..=8) => (ptr(None, (-200.0, 60.0 - 20.0 * (step - 2) as f32), None), 50),
            ("seam", 9) => (ptr(None, (-200.0, -60.0), Some(false)), 2500),
            ("seam", 10) => (ptr(None, (-200.0, -60.0), Some(true)), 50),
            ("seam", 11..=14) => (ptr(None, (-200.0, -60.0 + 20.0 * (step - 10) as f32), None), 50),
            ("seam", 15) => (ptr(None, (-200.0, 20.0), None), 4000),
            ("seam", 16) => (ptr(None, (-200.0, 20.0), Some(false)), 0),
            // 锁定时按住图往上拖 300 点
            ("scroll", 0) => (ptr(Some(DebugAt::Seam(0)), (-200.0, 100.0), Some(true)), 50),
            ("scroll", 1..=6) => (ptr(None, (-200.0, 100.0 - 50.0 * step as f32), None), 50),
            ("scroll", 7) => (ptr(None, (-200.0, -200.0), Some(false)), 3000),
            ("scroll", 8) => {
                f.debug_wheel(gpu, -400.0);
                (None, 3000)
            }
            ("scroll", 9) => (ptr(Some(DebugAt::Bar), (0.0, 0.0), Some(true)), 50),
            ("scroll", 10..=12) => (ptr(None, (0.0, 60.0 * (step - 9) as f32), None), 50),
            ("scroll", 13) => (ptr(None, (0.0, 180.0), None), 3000),
            ("scroll", 14) => (ptr(None, (0.0, 180.0), Some(false)), 0),
            ("band", 0) => {
                f.debug_subtitles();
                (None, 3000)
            }
            ("band", 1) => (ptr(Some(DebugAt::Band), (0.0, 0.0), Some(true)), 50),
            ("band", 2..=4) => (ptr(None, (0.0, -20.0 * (step - 1) as f32), None), 50),
            ("band", 5) => (ptr(None, (0.0, -60.0), None), 3000),
            ("band", 6) => (ptr(None, (0.0, -60.0), Some(false)), 0),
            _ => return,
        };
        if let Some((target, at, button)) = action {
            f.debug_pointer(gpu, target, at, button);
        }
        self.timers.push((Instant::now() + Duration::from_millis(wait), Delayed::StitchDrag(step + 1)));
    }

    fn shoot(&mut self) {
        let gpu = self.gpu.as_ref().unwrap();
        let Some(s) = self.session.as_mut().filter(|s| s.ending.is_none() && !s.hidden) else { return };
        let proxy = self.proxy.clone();
        s.shoot(gpu, move |i, r| {
            let _ = proxy.send_event(AppEvent::Shot(i, r));
        });
    }

    fn open_settings(&mut self, el: &ActiveEventLoop) {
        if let Some(s) = &mut self.settings {
            s.focus();
            return;
        }
        let (x, y) = platform::mouse_location();
        let area = monitors(el)
            .into_iter()
            .find(|m| x >= m.frame[0] && x < m.frame[0] + m.frame[2] && y >= m.frame[1] && y < m.frame[1] + m.frame[3])
            .map(|m| platform::visible_frame(m.id).unwrap_or(m.frame))
            .unwrap_or([0.0, 0.0, 1440.0, 900.0]);
        match settings::Settings::new(el, self.gpu.as_ref().unwrap(), area) {
            Ok(s) => self.settings = Some(s),
            Err(e) => log::write(&format!("打开设置失败：{e}")),
        }
    }

    fn set_shoot_key(&mut self, active: bool) {
        self.bindings.set_shoot_active(active);
        if let Some(t) = &mut self.tray {
            t.update(self.session.is_some());
        }
    }

    fn start_session(&mut self, el: &ActiveEventLoop, rect: [f64; 4], monitor: MonitorInfo) {
        let gpu = self.gpu.as_ref().unwrap();
        match continuous::Session::new(el, gpu, rect, monitor) {
            Ok(s) => self.session = Some(s),
            Err(e) => {
                log::write(&format!("开始连续截图失败：{e}"));
                return;
            }
        }
        self.set_shoot_key(true);
    }

    /// 取消连续截图，截到的图都不要；还没返回的截图回来时会被丢掉
    fn cancel_session(&mut self) {
        let gpu = self.gpu.as_ref().unwrap();
        if let Some(mut s) = self.session.take() {
            s.hide(gpu);
        }
        self.set_shoot_key(false);
    }

    fn end_session(&mut self, el: &ActiveEventLoop, mode: continuous::EndMode) {
        let gpu = self.gpu.as_ref().unwrap();
        let Some(s) = &mut self.session else { return };
        s.hide(gpu);
        s.ending = Some(mode);
        self.set_shoot_key(false);
        self.finish_session_if_ready(el);
    }

    /// 结束后等还没返回的截图都回来，再决定怎么保存
    fn finish_session_if_ready(&mut self, el: &ActiveEventLoop) {
        if !self.session.as_ref().is_some_and(|s| s.ending.is_some() && s.pending == 0) {
            return;
        }
        let s = self.session.take().unwrap();
        let mode = s.ending.unwrap();
        if let Some(t) = &mut self.tray {
            t.update(false);
        }
        let monitor = s.monitor.clone();
        let area = platform::visible_frame(monitor.id).unwrap_or(monitor.frame);
        let frames: Vec<capture::Image> = s.shots.into_values().collect();
        let gpu = self.gpu.as_ref().unwrap();
        // 只有一张时没什么可拼的，直接保存；逐张保存仍然打开窗口，可以先看一眼再决定
        let view = match (frames.len(), mode) {
            (0, _) => return,
            (1, continuous::EndMode::Stitch) => {
                output::save_to_folder(&frames[0]);
                self.toast_at("已保存到截图文件夹", area);
                return;
            }
            (_, continuous::EndMode::Stitch) => finish::Finish::new(el, gpu, frames, &monitor).map(finish::View::Stitch),
            (_, continuous::EndMode::Separate) => {
                gallery::Gallery::new(el, gpu, frames, &monitor).map(finish::View::Gallery)
            }
        };
        match view {
            Ok(v) => self.finishes.push(v),
            Err(e) => log::write(&format!("打开保存窗口失败：{e}")),
        }
    }

    fn finish_action(&mut self, i: usize, action: finish::FinishAction) {
        let closing = matches!(action, finish::FinishAction::Closed | finish::FinishAction::Saved(_));
        if let finish::FinishAction::Toast(t) | finish::FinishAction::Saved(t) = &action {
            self.toast(t);
        }
        if closing {
            let gpu = self.gpu.as_ref().unwrap();
            let mut f = self.finishes.remove(i);
            f.host_mut().paint(gpu, true, |_| {});
            platform::park(&f.host().window);
        }
    }

    /// 显示器变了就重建遮罩窗口
    fn ensure_overlay(&mut self, el: &ActiveEventLoop) {
        let now = monitors(el);
        if self.overlay.as_ref().is_some_and(|o| o.monitors() == now) {
            return;
        }
        log::write("显示器有变化，重建遮罩");
        self.overlay = None;
        match Overlay::new(el, self.gpu.as_ref().unwrap(), &now) {
            Ok(o) => self.overlay = Some(o),
            Err(e) => log::write(&format!("准备截屏失败：{e}")),
        }
    }

    fn check_permission(&mut self) -> bool {
        if platform::has_permission() {
            return true;
        }
        platform::request_permission();
        show_permission_alert();
        false
    }

    fn begin_overlay(&mut self, el: &ActiveEventLoop, mode: Mode) {
        if let Some(o) = &self.overlay
            && o.is_open()
        {
            o.refocus();
            return;
        }
        if !self.check_permission() {
            return;
        }
        self.ensure_overlay(el);
        let gpu = self.gpu.as_ref().unwrap();
        let Some(o) = &mut self.overlay else { return };
        if let Err(e) = o.begin(gpu, mode) {
            o.close(gpu);
            self.report_capture_error(&e);
        }
    }

    fn report_capture_error(&mut self, e: &str) {
        log::write(&format!("截图失败：{e}"));
        if platform::has_permission() {
            self.toast(&format!("截图失败：{e}"));
        } else {
            show_permission_alert();
        }
    }

    fn full_screen(&mut self, el: &ActiveEventLoop) {
        if !self.check_permission() {
            return;
        }
        self.ensure_overlay(el);
        let Some(o) = &self.overlay else { return };
        let (x, y) = platform::mouse_location();
        let i = o.screen_at(x, y).unwrap_or(0);
        let monitor = o.screens[i].v.monitor.clone();
        let result = o.capture_one(i);
        match result {
            Ok(img) => {
                output::copy(&img);
                output::save_to_folder(&img);
                let area = platform::visible_frame(monitor.id).unwrap_or(monitor.frame);
                self.toast_at("全屏截图已保存并复制", area);
            }
            Err(e) => self.report_capture_error(&e),
        }
    }

    fn pin_action(&mut self, idx: usize, action: pin::PinAction) {
        match action {
            pin::PinAction::Close => {
                self.pins.remove(idx);
            }
            pin::PinAction::Copy => {
                output::copy(&self.pins[idx].image);
                self.toast("已复制");
            }
            pin::PinAction::Save => {
                output::save_to_folder(&self.pins[idx].image);
                self.toast("已保存到截图文件夹");
            }
        }
    }

    fn handle_outcome(&mut self, el: &ActiveEventLoop, outcome: Outcome) {
        let gpu = self.gpu.as_ref().unwrap();
        if let Some(o) = &mut self.overlay {
            o.close(gpu);
        }
        match outcome {
            Outcome::Close => {
                platform::restore_frontmost();
            }
            Outcome::Copy(img) => {
                if !output::copy(&img) {
                    self.toast("复制失败");
                }
                platform::restore_frontmost();
            }
            Outcome::Save(img) => {
                output::save_to_folder(&img);
                platform::restore_frontmost();
                self.toast("已保存到截图文件夹");
            }
            Outcome::Color(hex) => {
                output::copy_text(&hex);
                platform::restore_frontmost();
                self.toast(&format!("已复制颜色 {hex}"));
            }
            Outcome::Pin(img, frame) => {
                let id = self.next_pin;
                self.next_pin += 1;
                match pin::Pin::new(el, self.gpu.as_ref().unwrap(), id, img, frame) {
                    Ok(p) => self.pins.push(p),
                    Err(e) => log::write(&format!("钉图失败：{e}")),
                }
            }
            Outcome::Picked(rect, monitor) => {
                platform::restore_frontmost();
                self.start_session(el, rect, monitor);
            }
        }
    }

    fn menu(&mut self, el: &ActiveEventLoop, id: &str) {
        let later = |app: &mut App, a: Action| {
            // 等菜单收起后再冻结画面
            app.timers.push((Instant::now() + Duration::from_millis(150), Delayed::Run(a)));
        };
        match id {
            tray::REGION => later(self, Action::Region),
            tray::CONTINUOUS => later(self, Action::Continuous),
            tray::FULL_SCREEN => self.full_screen(el),
            tray::OPEN_FOLDER => {
                let f = prefs::save_folder();
                let _ = std::fs::create_dir_all(&f);
                platform::open_folder(&f);
            }
            tray::SETTINGS => self.open_settings(el),
            tray::UPDATE => self.update_clicked(el),
            tray::QUIT => self.quit(el),
            other => {
                let Some((n, action)) = pin::parse_menu_id(other) else { return };
                let Some(i) = self.pins.iter().position(|p| p.id == n) else { return };
                match action {
                    "copy" => self.pin_action(i, pin::PinAction::Copy),
                    "save" => self.pin_action(i, pin::PinAction::Save),
                    "close" => self.pin_action(i, pin::PinAction::Close),
                    "reset" => self.pins[i].reset_zoom(),
                    _ => {}
                }
            }
        }
    }

    fn set_update(&mut self, state: update::State) {
        self.update = state;
        if let Some(t) = &self.tray {
            t.set_update(&self.update);
        }
    }

    fn check_update(&mut self, manual: bool) {
        // 正在下载或已经准备好时不用再查
        if !matches!(self.update, update::State::Idle | update::State::Available(_)) {
            return;
        }
        self.set_update(update::State::Checking);
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = proxy.send_event(AppEvent::UpdateChecked { manual, result: update::check() });
        });
    }

    fn update_checked(&mut self, manual: bool, result: Result<Option<update::Release>, String>) {
        match result {
            Ok(Some(r)) => {
                log::write(&format!("发现新版本 {}", r.version));
                self.set_update(update::State::Available(r.clone()));
                if !manual && matches!(self.auto, Some(Delayed::UpdateScript)) {
                    self.download_update(r);
                } else if manual {
                    self.offer_update(r);
                } else if r.first_notice() {
                    self.toast(&format!("有新版本 {}，可以在菜单里更新", r.version));
                }
            }
            Ok(None) => {
                self.set_update(update::State::Idle);
                if manual {
                    self.toast(&format!("已经是最新版本 {}", update::Version::current()));
                }
            }
            Err(e) => {
                log::write(&format!("检查更新失败：{e}"));
                self.set_update(update::State::Idle);
                if manual {
                    show_update_error("没能检查更新", &e);
                }
            }
        }
    }

    fn update_clicked(&mut self, el: &ActiveEventLoop) {
        match &self.update {
            update::State::Idle => self.check_update(true),
            update::State::Available(r) => self.offer_update(r.clone()),
            update::State::Ready(_) => self.install_update(el),
            update::State::Checking | update::State::Downloading(_) => {}
        }
    }

    fn offer_update(&mut self, r: update::Release) {
        let action = if update::CAN_INSTALL { "现在更新" } else { "打开下载页面" };
        if !platform::confirm(false, &format!("有新版本 {}", r.version), &r.notes, action, "以后再说") {
            return;
        }
        if update::CAN_INSTALL {
            self.download_update(r);
        } else {
            platform::open_folder(std::path::Path::new(update::RELEASE_PAGE));
        }
    }

    fn download_update(&mut self, r: update::Release) {
        self.set_update(update::State::Downloading(r.clone()));
        self.toast("正在下载新版本，装好后会自动重新打开");
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = proxy.send_event(AppEvent::UpdateDownloaded(update::download(&r)));
        });
    }

    fn update_downloaded(&mut self, el: &ActiveEventLoop, result: Result<update::Staged, String>) {
        match result {
            Ok(staged) => {
                log::write("新版本已下载并通过验证");
                self.set_update(update::State::Ready(staged));
                if self.is_busy() {
                    self.toast("新版本已准备好，可以在菜单里重新打开");
                } else {
                    self.install_update(el);
                }
            }
            Err(e) => {
                log::write(&format!("更新失败：{e}"));
                if let update::State::Downloading(r) = std::mem::replace(&mut self.update, update::State::Idle) {
                    self.set_update(update::State::Available(r));
                }
                show_update_error("更新没有完成", &e);
            }
        }
    }

    /// 有正在进行的截图、没保存的图或钉图时，不能自己重新打开
    fn is_busy(&self) -> bool {
        self.session.is_some()
            || !self.finishes.is_empty()
            || !self.pins.is_empty()
            || self.overlay.as_ref().is_some_and(|o| o.is_open())
    }

    fn install_update(&mut self, el: &ActiveEventLoop) {
        if self.is_busy()
            && !platform::confirm(
                true,
                "现在重新打开吗？",
                "钉在桌面的图片和还没保存的截图会关闭。",
                "重新打开",
                "取消",
            )
        {
            return;
        }
        let update::State::Ready(staged) = &self.update else { return };
        match staged.install(true) {
            Ok(()) => {
                log::write("已换成新版本，准备重新打开");
                el.exit();
            }
            Err(e) => {
                log::write(&format!("安装更新失败：{e}"));
                show_update_error("更新没有完成", &e);
            }
        }
    }

    /// 退出时如果新版本已经准备好，顺便换上，下次打开就是新版本
    fn quit(&mut self, el: &ActiveEventLoop) {
        if let update::State::Ready(staged) = &self.update
            && let Err(e) = staged.install(false)
        {
            log::write(&format!("退出时安装更新失败：{e}"));
        }
        el.exit();
    }

    fn next_wake(&mut self) -> Option<Instant> {
        let gpu = self.gpu.as_ref()?;
        let mut next: Option<Instant> = None;
        let mut take = |t: Option<Instant>| {
            if let Some(t) = t {
                next = Some(next.map_or(t, |n| n.min(t)));
            }
        };
        for (t, _) in &self.timers {
            take(Some(*t));
        }
        if let Some(t) = &mut self.toast {
            take(t.tick(gpu));
            take(t.host.repaint_at);
        }
        if let Some(o) = &self.overlay {
            for s in &o.screens {
                take(s.host.repaint_at);
            }
        }
        for p in &self.pins {
            take(p.host.repaint_at);
        }
        for f in &self.finishes {
            take(f.host().repaint_at);
        }
        if let Some(st) = &self.settings {
            take(st.host.repaint_at);
        }
        if let Some(s) = &mut self.session {
            take(s.tick(gpu));
        }
        next
    }

    fn fire_due(&mut self, el: &ActiveEventLoop) {
        let now = Instant::now();
        let (due, rest): (Vec<_>, Vec<_>) = self.timers.drain(..).partition(|(t, _)| *t <= now);
        self.timers = rest;
        for (_, d) in due {
            match d {
                Delayed::Run(a) => self.run(el, a),
                Delayed::Script => self.script(el),
                Delayed::ContScript(step) => self.cont_script(el, step),
                Delayed::Settings => self.open_settings(el),
                Delayed::CheckUpdate => {
                    self.check_update(false);
                    self.timers.push((Instant::now() + update::CHECK_INTERVAL, Delayed::CheckUpdate));
                }
                Delayed::UpdateScript => self.check_update(std::env::args().any(|a| a == "ask")),
                Delayed::StitchScript => self.stitch_script(el),
                Delayed::StitchDrag(step) => self.stitch_drag(step),
            }
        }
        if let Some(t) = &mut self.toast
            && t.host.repaint_at.is_some_and(|r| r <= now)
        {
            t.host.repaint_at = None;
            t.host.window.request_redraw();
        }
        let hosts = self
            .overlay
            .iter_mut()
            .flat_map(|o| o.screens.iter_mut().map(|s| &mut s.host))
            .chain(self.pins.iter_mut().map(|p| &mut p.host))
            .chain(self.finishes.iter_mut().map(|f| f.host_mut()))
            .chain(self.settings.iter_mut().map(|s| &mut s.host));
        for h in hosts {
            if h.repaint_at.is_some_and(|r| r <= now) {
                h.repaint_at = None;
                h.window.request_redraw();
            }
        }
        if let Some(s) = &mut self.session {
            s.redraw_due(now);
        }
    }
}

impl Overlay {
    /// 截一块屏幕的完整画面（全屏截图用）
    fn capture_one(&self, i: usize) -> Result<capture::Image, String> {
        self.capture_screen(i).map(|s| s.to_image())
    }
}

fn show_permission_alert() {
    if platform::confirm(
        true,
        "需要屏幕录制权限",
        "请在“系统设置 › 隐私与安全性 › 屏幕与系统录音”中允许“截图”，然后重新打开本应用。",
        "打开系统设置",
        "稍后",
    ) {
        platform::open_privacy_settings();
    }
}

fn show_update_error(title: &str, text: &str) {
    if platform::confirm(true, title, text, "打开下载页面", "关闭") {
        platform::open_folder(std::path::Path::new(update::RELEASE_PAGE));
    }
}

/// 当前所有屏幕
fn monitors(el: &ActiveEventLoop) -> Vec<MonitorInfo> {
    el.available_monitors()
        .map(|m| {
            let scale = m.scale_factor();
            #[cfg(target_os = "macos")]
            {
                use winit::platform::macos::MonitorHandleExtMacOS;
                let id = m.native_id();
                let b = objc2_core_graphics::CGDisplayBounds(id);
                MonitorInfo { id, frame: [b.origin.x, b.origin.y, b.size.width, b.size.height], scale, x: 0, y: 0, width: m.size().width, height: m.size().height }
            }
            #[cfg(not(target_os = "macos"))]
            {
                let p = m.position().to_logical::<f64>(scale);
                let s = m.size().to_logical::<f64>(scale);
                MonitorInfo {
                    id: 0,
                    frame: [p.x, p.y, s.width, s.height],
                    scale,
                    x: p.x.round() as i32,
                    y: p.y.round() as i32,
                    width: m.size().width,
                    height: m.size().height,
                }
            }
        })
        .collect()
}

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.gpu.is_none() {
            self.init(el);
        }
    }

    fn new_events(&mut self, el: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            self.fire_due(el);
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::HotKey(id) => {
                if let Some(a) = self.bindings.action_for(id) {
                    self.run(el, a);
                }
            }
            AppEvent::Menu(id) => self.menu(el, &id),
            AppEvent::UpdateChecked { manual, result } => self.update_checked(manual, result),
            AppEvent::UpdateDownloaded(r) => self.update_downloaded(el, r),
            AppEvent::Shot(i, r) => {
                let img = match r {
                    Ok(img) => Some(img.0),
                    Err(e) => {
                        log::write(&format!("连续截图失败 {e}"));
                        self.toast("截图失败，请检查屏幕录制权限");
                        None
                    }
                };
                if let Some(s) = &mut self.session {
                    s.shot_done(i, img);
                }
                self.finish_session_if_ready(el);
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let gpu = self.gpu.as_ref().unwrap();
        if let Some(o) = &mut self.overlay
            && let Some(i) = o.index_of(id)
        {
            if let Some(out) = o.window_event(gpu, i, &event) {
                self.handle_outcome(el, out);
            }
            return;
        }
        if let Some(s) = &mut self.session
            && s.owns(id)
        {
            match s.window_event(gpu, id, &event) {
                Some(continuous::HudItem::Shoot) => self.shoot(),
                Some(continuous::HudItem::Cancel) => self.cancel_session(),
                Some(continuous::HudItem::End(mode)) => self.end_session(el, mode),
                None => {}
            }
            return;
        }
        if let Some(st) = &mut self.settings
            && st.host.id() == id
        {
            let mut effects = Vec::new();
            let close = st.window_event(gpu, &mut self.bindings, &event, &mut effects);
            if close {
                let mut st = self.settings.take().unwrap();
                st.host.paint(gpu, true, |_| {});
                platform::park(&st.host.window);
            }
            if !effects.is_empty()
                && let Some(t) = &mut self.tray
            {
                t.update(self.session.is_some());
            }
            return;
        }
        if let Some(i) = self.finishes.iter().position(|f| f.host().id() == id) {
            if let Some(a) = self.finishes[i].window_event(gpu, &event) {
                self.finish_action(i, a);
            }
            return;
        }
        if let Some(i) = self.pins.iter().position(|p| p.host.id() == id) {
            if let Some(a) = self.pins[i].window_event(gpu, &event) {
                self.pin_action(i, a);
            }
            return;
        }
        if let Some(t) = &mut self.toast
            && t.host.id() == id
        {
            t.host.on_event(gpu, &event);
            if matches!(event, WindowEvent::RedrawRequested) {
                t.paint(gpu);
            }
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        match self.next_wake() {
            Some(t) => el.set_control_flow(ControlFlow::WaitUntil(t)),
            None => el.set_control_flow(ControlFlow::Wait),
        }
    }
}

fn main() {
    let mut builder = EventLoop::<AppEvent>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        // 不在程序坞里显示图标；不要默认菜单，否则 ⌘Q 会直接退出程序
        builder.with_activation_policy(ActivationPolicy::Accessory).with_default_menu(false);
    }
    let event_loop = builder.build().expect("创建事件循环失败");

    let proxy: EventLoopProxy<AppEvent> = event_loop.create_proxy();
    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        if e.state == HotKeyState::Pressed {
            let _ = proxy.send_event(AppEvent::HotKey(e.id));
        }
    }));
    let proxy = event_loop.create_proxy();
    tray_icon::menu::MenuEvent::set_event_handler(Some(Arc::new(move |e: tray_icon::menu::MenuEvent| {
        let _ = proxy.send_event(AppEvent::Menu(e.id.0.clone()));
    })));

    let bindings = match Bindings::new() {
        Ok(b) => b,
        Err(e) => {
            log::write(&format!("无法注册全局快捷键：{e}"));
            std::process::exit(1);
        }
    };
    let auto = std::env::args().skip_while(|a| a != "--auto").nth(1).and_then(|a| match a.as_str() {
        "region" => Some(Delayed::Run(Action::Region)),
        "full" => Some(Delayed::Run(Action::FullScreen)),
        "continuous" => Some(Delayed::Run(Action::Continuous)),
        "script" | "pin" => Some(Delayed::Script),
        "cont" => Some(Delayed::ContScript(0)),
        "settings" => Some(Delayed::Settings),
        "update" => Some(Delayed::UpdateScript),
        "stitch" => Some(Delayed::StitchScript),
        _ => None,
    });
    let proxy = event_loop.create_proxy();
    let mut app = App {
        gpu: None,
        bindings,
        tray: None,
        toast: None,
        overlay: None,
        timers: Vec::new(),
        pins: Vec::new(),
        next_pin: 1,
        session: None,
        finishes: Vec::new(),
        settings: None,
        proxy,
        auto,
        update: update::State::Idle,
    };
    event_loop.run_app(&mut app).expect("事件循环出错");
}
