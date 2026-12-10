//! 截屏。macOS 用 ScreenCaptureKit，其他平台用 xcap。
//! 每块屏幕一个 Capturer，在启动时建好，截图时直接用。

/// 一张截图的原始像素
pub struct Shot {
    pub width: u32,
    pub height: u32,
    /// 每行字节数，可能比 width * 4 大
    pub stride: u32,
    /// true 表示字节顺序是 B G R A，否则是 R G B A
    pub bgra: bool,
    data: Data,
}

impl Shot {
    pub fn bytes(&self) -> &[u8] {
        self.data.bytes()
    }

    /// 裁出一块区域（物理像素），像素和色彩空间都保持原样
    pub fn crop(&self, x0: u32, y0: u32, x1: u32, y1: u32) -> Image {
        let (x1, y1) = (x1.min(self.width), y1.min(self.height));
        let (x0, y0) = (x0.min(x1), y0.min(y1));
        Image { width: x1 - x0, height: y1 - y0, rgba: self.crop_raw_rgba(x0, y0, x1, y1), cs: self.color_space() }
    }

    pub fn to_image(&self) -> Image {
        self.crop(0, 0, self.width, self.height)
    }

    /// 某个像素的颜色（R, G, B），按截图自己的色彩空间
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 3]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = (y * self.stride + x * 4) as usize;
        let p = &self.bytes()[i..i + 4];
        Some(if self.bgra { [p[2], p[1], p[0]] } else { [p[0], p[1], p[2]] })
    }

    /// 直接按字节裁出一块区域，返回紧密排列的 RGBA，不做色彩转换
    fn crop_raw_rgba(&self, x0: u32, y0: u32, x1: u32, y1: u32) -> Vec<u8> {
        let bytes = self.bytes();
        let mut out = Vec::with_capacity(((x1 - x0) * (y1 - y0) * 4) as usize);
        for y in y0..y1 {
            let row = (y * self.stride) as usize;
            let line = &bytes[row + x0 as usize * 4..row + x1 as usize * 4];
            if self.bgra {
                for px in line.chunks_exact(4) {
                    out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
                }
            } else {
                out.extend_from_slice(line);
            }
        }
        out
    }
}

pub type Result<T> = std::result::Result<T, String>;

#[cfg(target_os = "macos")]
pub type ColorSpace = objc2_core_foundation::CFRetained<objc2_core_graphics::CGColorSpace>;
#[cfg(not(target_os = "macos"))]
#[derive(Clone)]
pub struct ColorSpace;

/// 一张紧密排列的 RGBA 图片。像素按 `cs` 色彩空间解释（没有时当作 sRGB）。
#[derive(Clone)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub cs: Option<ColorSpace>,
}

/// 准备截图时需要的屏幕信息
#[derive(Clone, PartialEq, Debug)]
pub struct MonitorInfo {
    /// macOS 上是 CGDirectDisplayID，其他平台不用
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub id: u32,
    /// 屏幕在全局坐标里的位置和大小（点，原点在主屏幕左上角）
    pub frame: [f64; 4],
    pub scale: f64,
    /// 左上角的逻辑坐标，macOS 上不用
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub x: i32,
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub y: i32,
    /// 物理像素尺寸
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub width: u32,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub height: u32,
}

#[cfg(target_os = "macos")]
pub use mac::{Capturer, RegionCapturer, capture_all, prepare, warm_up, window_frames};
#[cfg(target_os = "macos")]
use mac::Data;
#[cfg(not(target_os = "macos"))]
pub use other::{Capturer, RegionCapturer, capture_all, prepare, warm_up, window_frames};

/// 交给其他线程的图片（色彩空间对象只读，可以跨线程）
pub struct SendImage(pub Image);
unsafe impl Send for SendImage {}
#[cfg(not(target_os = "macos"))]
use other::Data;

#[cfg(target_os = "macos")]
mod mac {
    use std::sync::mpsc;
    use std::time::Duration;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::{AllocAnyThread, available};
    use objc2_core_foundation::{CFData, CFRetained, CGRect};
    use objc2_core_graphics::{
        CGColorSpace, CGDataProvider, CGDisplayBounds, CGImage, CGImageByteOrderInfo, kCGColorSpaceSRGB,
    };
    use objc2_foundation::{NSArray, NSError};
    use objc2_screen_capture_kit::{
        SCCaptureResolutionType, SCContentFilter, SCScreenshotManager, SCShareableContent,
        SCStreamConfiguration,
    };

    use super::{MonitorInfo, Result, Shot};

    pub(super) struct Data {
        pixels: CFRetained<CFData>,
        image: CFRetained<CGImage>,
    }

    impl Data {
        pub(super) fn bytes(&self) -> &[u8] {
            // CFData 不会被修改，借用期间一直有效
            unsafe { self.pixels.as_bytes_unchecked() }
        }
    }

    impl Shot {
        /// 截图的色彩空间。按区域截图时是显示器自己的色彩空间，不一定是 sRGB。
        pub fn color_space(&self) -> Option<CFRetained<CGColorSpace>> {
            CGImage::color_space(Some(&self.data.image))
        }
    }

    impl Shot {
        /// 某个像素转换成 sRGB 后的颜色
        pub fn pixel_srgb(&self, x: u32, y: u32) -> Option<[u8; 3]> {
            use objc2_core_foundation::{CGPoint, CGSize};
            use objc2_core_graphics::{CGBitmapContextCreate, CGContext, CGImageAlphaInfo};
            if x >= self.width || y >= self.height {
                return None;
            }
            let one = CGImage::with_image_in_rect(
                Some(&self.data.image),
                CGRect::new(CGPoint::new(x as f64, y as f64), CGSize::new(1.0, 1.0)),
            )?;
            let mut buf = [0u8; 4];
            let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
            let info = CGImageByteOrderInfo::Order32Big.0 | CGImageAlphaInfo::PremultipliedLast.0;
            let ctx = unsafe { CGBitmapContextCreate(buf.as_mut_ptr().cast(), 1, 1, 8, 4, srgb.as_deref(), info) }?;
            CGContext::draw_image(
                Some(&ctx),
                CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1.0, 1.0)),
                Some(&one),
            );
            drop(ctx);
            Some([buf[0], buf[1], buf[2]])
        }
    }

    /// 屏幕上的普通窗口（第 0 层、不是自己的、不透明、宽高都大于 40 点），全局坐标（点）
    pub fn window_frames() -> Vec<[f64; 4]> {
        use objc2::runtime::AnyObject;
        use objc2_core_graphics::{CGWindowListCopyWindowInfo, CGWindowListOption};
        use objc2_foundation::{NSDictionary, NSNumber, NSString};
        let Some(list) = CGWindowListCopyWindowInfo(
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
            0,
        ) else {
            return vec![];
        };
        // CFArray 和 NSArray 可以直接互相转换
        let arr: &NSArray<NSDictionary<NSString, AnyObject>> = unsafe { &*((&*list) as *const _ as *const _) };
        let me = std::process::id() as i64;
        let num = |d: &NSDictionary<NSString, AnyObject>, k: &str| -> Option<f64> {
            d.objectForKey(&NSString::from_str(k))?.downcast::<NSNumber>().ok().map(|n| n.as_f64())
        };
        let mut out = Vec::new();
        for info in arr.iter() {
            if num(&info, "kCGWindowLayer") != Some(0.0) {
                continue;
            }
            if num(&info, "kCGWindowOwnerPID").map(|p| p as i64) == Some(me) {
                continue;
            }
            if num(&info, "kCGWindowAlpha").is_none_or(|a| a <= 0.01) {
                continue;
            }
            let Some(b) = info
                .objectForKey(&NSString::from_str("kCGWindowBounds"))
                .and_then(|b| b.downcast::<NSDictionary>().ok())
            else {
                continue;
            };
            let b: &NSDictionary<NSString, AnyObject> = unsafe { &*((&*b) as *const NSDictionary as *const _) };
            let (Some(x), Some(y), Some(w), Some(h)) = (num(b, "X"), num(b, "Y"), num(b, "Width"), num(b, "Height"))
            else {
                continue;
            };
            if w > 40.0 && h > 40.0 {
                out.push([x, y, w, h]);
            }
        }
        out
    }

    /// 启动时截一个像素，让 ScreenCaptureKit 提前完成初始化，第一次截图更快
    pub fn warm_up() {
        if available!(macos = 15.2) {
            let block = RcBlock::new(|_img: *mut CGImage, _err: *mut NSError| {});
            let r = CGRect::new(
                objc2_core_foundation::CGPoint::new(0.0, 0.0),
                objc2_core_foundation::CGSize::new(1.0, 1.0),
            );
            unsafe { SCScreenshotManager::captureImageInRect_completionHandler(r, Some(&block)) };
        }
    }

    /// 连续截图用：截屏幕上的固定区域，排除本程序自己的所有窗口（边框、控制条、提示）
    pub struct RegionCapturer {
        filter: Retained<SCContentFilter>,
        config: Retained<SCStreamConfiguration>,
    }

    impl RegionCapturer {
        /// `rect` 是区域在屏幕里的位置（点，原点在屏幕左上角）
        pub fn new(display: u32, rect: [f64; 4], scale: f64) -> Result<RegionCapturer> {
            use objc2_core_foundation::{CGPoint, CGSize};
            let (tx, rx) = mpsc::channel();
            let block = RcBlock::new(move |content: *mut SCShareableContent, err: *mut NSError| {
                let r = unsafe { Retained::retain(content) }.ok_or_else(|| describe(err));
                let _ = tx.send(SendBox(r));
            });
            unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&block) };
            let content = rx
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| "读取屏幕列表超时".to_string())?
                .0
                .map_err(|e| format!("读取屏幕列表失败：{e}"))?;
            let displays = unsafe { content.displays() };
            let d = displays
                .iter()
                .find(|d| unsafe { d.displayID() } == display)
                .ok_or_else(|| format!("找不到显示器 {display}"))?;
            let me = std::process::id() as i32;
            let apps = unsafe { content.applications() };
            let mine: Vec<Retained<objc2_screen_capture_kit::SCRunningApplication>> =
                apps.iter().filter(|a| unsafe { a.processID() } == me).collect();
            let filter = unsafe {
                SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                    SCContentFilter::alloc(),
                    &d,
                    &NSArray::from_retained_slice(&mine),
                    &NSArray::new(),
                )
            };
            let config = unsafe { SCStreamConfiguration::new() };
            unsafe {
                config.setShowsCursor(false);
                config.setCaptureResolution(SCCaptureResolutionType::Best);
                config.setColorSpaceName(kCGColorSpaceSRGB);
                config.setSourceRect(CGRect::new(CGPoint::new(rect[0], rect[1]), CGSize::new(rect[2], rect[3])));
                config.setWidth((rect[2] * scale).round() as usize);
                config.setHeight((rect[3] * scale).round() as usize);
            }
            Ok(RegionCapturer { filter, config })
        }

        /// 异步截图，完成后在 ScreenCaptureKit 的线程上调用 `done`
        pub fn capture(&self, done: impl FnOnce(Result<super::SendImage>) + Send + 'static) {
            let done = std::sync::Mutex::new(Some(done));
            let block = RcBlock::new(move |img: *mut CGImage, err: *mut NSError| {
                let r = match std::ptr::NonNull::new(img) {
                    Some(img) => shot_from_image(unsafe { CFRetained::retain(img) }).map(|s| super::SendImage(s.to_image())),
                    None => Err(describe(err)),
                };
                if let Some(f) = done.lock().unwrap().take() {
                    f(r);
                }
            });
            unsafe {
                SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                    &self.filter,
                    &self.config,
                    Some(&block),
                )
            };
        }
    }

    /// 把 Objective-C 对象从回调线程传回主线程
    struct SendBox<T>(T);
    unsafe impl<T> Send for SendBox<T> {}

    pub enum Capturer {
        /// macOS 15.2 起：直接按屏幕区域截图，比用过滤器快一倍左右
        Rect(CGRect),
        /// 更早的系统：用过滤器截整块屏幕
        Filter { filter: Retained<SCContentFilter>, config: Retained<SCStreamConfiguration> },
    }

    pub fn prepare(monitors: &[MonitorInfo]) -> Result<Vec<Capturer>> {
        if available!(macos = 15.2) {
            return Ok(monitors.iter().map(|m| Capturer::Rect(CGDisplayBounds(m.id))).collect());
        }

        let (tx, rx) = mpsc::channel();
        let block = RcBlock::new(move |content: *mut SCShareableContent, err: *mut NSError| {
            let r = unsafe { Retained::retain(content) }.ok_or_else(|| describe(err));
            let _ = tx.send(SendBox(r));
        });
        unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&block) };
        let content = rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| "读取屏幕列表超时".to_string())?
            .0
            .map_err(|e| format!("读取屏幕列表失败（可能没有屏幕录制权限）：{e}"))?;

        let displays = unsafe { content.displays() };
        let mut out = Vec::new();
        for m in monitors {
            let display = displays
                .iter()
                .find(|d| unsafe { d.displayID() } == m.id)
                .ok_or_else(|| format!("ScreenCaptureKit 里找不到显示器 {}", m.id))?;
            let filter = unsafe {
                SCContentFilter::initWithDisplay_excludingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    &NSArray::new(),
                )
            };
            let config = unsafe { SCStreamConfiguration::new() };
            unsafe {
                config.setWidth(m.width as usize);
                config.setHeight(m.height as usize);
                config.setShowsCursor(false);
                config.setCaptureResolution(SCCaptureResolutionType::Best);
                config.setColorSpaceName(kCGColorSpaceSRGB);
                // kCVPixelFormatType_32BGRA
                config.setPixelFormat(u32::from_be_bytes(*b"BGRA"));
            }
            out.push(Capturer::Filter { filter, config });
        }
        Ok(out)
    }

    /// 同时截所有屏幕，等全部返回
    pub fn capture_all(capturers: &[&Capturer]) -> Vec<Result<Shot>> {
        let (tx, rx) = mpsc::channel();
        for (i, c) in capturers.iter().enumerate() {
            let tx = tx.clone();
            let block = RcBlock::new(move |img: *mut CGImage, err: *mut NSError| {
                // 在 ScreenCaptureKit 的回调线程里把像素取出来，不占主线程
                let r = match std::ptr::NonNull::new(img) {
                    Some(img) => shot_from_image(unsafe { CFRetained::retain(img) }),
                    None => Err(describe(err)),
                };
                let _ = tx.send((i, SendBox(r)));
            });
            unsafe {
                match c {
                    Capturer::Rect(rect) => {
                        SCScreenshotManager::captureImageInRect_completionHandler(*rect, Some(&block))
                    }
                    Capturer::Filter { filter, config } => {
                        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                            filter,
                            config,
                            Some(&block),
                        )
                    }
                }
            }
        }
        drop(tx);

        let mut out: Vec<Result<Shot>> =
            (0..capturers.len()).map(|_| Err("截屏超时".to_string())).collect();
        for _ in 0..capturers.len() {
            match rx.recv_timeout(Duration::from_secs(3)) {
                Ok((i, r)) => out[i] = r.0,
                Err(_) => break,
            }
        }
        out
    }

    fn shot_from_image(img: CFRetained<CGImage>) -> Result<Shot> {
        let width = CGImage::width(Some(&img)) as u32;
        let height = CGImage::height(Some(&img)) as u32;
        let stride = CGImage::bytes_per_row(Some(&img)) as u32;
        let bgra = CGImage::byte_order_info(Some(&img)) == CGImageByteOrderInfo::Order32Little;
        let provider = CGImage::data_provider(Some(&img));
        let pixels = CGDataProvider::data(provider.as_deref()).ok_or("读不到截图像素")?;
        Ok(Shot { width, height, stride, bgra, data: Data { pixels, image: img } })
    }

    fn describe(err: *mut NSError) -> String {
        match unsafe { err.as_ref() } {
            Some(e) => e.localizedDescription().to_string(),
            None => "未知错误".to_string(),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod other {
    use super::{MonitorInfo, Result, Shot};

    pub(super) struct Data(Vec<u8>);

    impl Data {
        pub(super) fn bytes(&self) -> &[u8] {
            &self.0
        }
    }

    impl Shot {
        pub fn color_space(&self) -> Option<super::ColorSpace> {
            None
        }
    }

    pub struct Capturer {
        monitor: xcap::Monitor,
    }

    impl Shot {
        pub fn pixel_srgb(&self, x: u32, y: u32) -> Option<[u8; 3]> {
            self.pixel(x, y)
        }
    }

    pub fn window_frames() -> Vec<[f64; 4]> {
        vec![]
    }

    pub struct RegionCapturer {
        monitor: xcap::Monitor,
        rect: [u32; 4],
    }

    impl RegionCapturer {
        pub fn new(display_x: i32, display_y: i32, rect: [f64; 4], scale: f64) -> Result<RegionCapturer> {
            let all = xcap::Monitor::all().map_err(|e| e.to_string())?;
            let monitor = all
                .into_iter()
                .find(|x| x.x().ok() == Some(display_x) && x.y().ok() == Some(display_y))
                .ok_or("找不到屏幕")?;
            let r = rect.map(|v| (v * scale).round() as u32);
            Ok(RegionCapturer { monitor, rect: r })
        }

        pub fn capture(&self, done: impl FnOnce(Result<super::SendImage>) + Send + 'static) {
            let r = self.monitor.capture_image().map_err(|e| e.to_string()).map(|img| {
                let (w, h) = img.dimensions();
                let shot = Shot { width: w, height: h, stride: w * 4, bgra: false, data: Data(img.into_raw()) };
                super::SendImage(shot.crop(self.rect[0], self.rect[1], self.rect[0] + self.rect[2], self.rect[1] + self.rect[3]))
            });
            done(r);
        }
    }

    pub fn warm_up() {}

    /// 按左上角的逻辑坐标找到 xcap 里对应的屏幕
    pub fn prepare(monitors: &[MonitorInfo]) -> Result<Vec<Capturer>> {
        let all = xcap::Monitor::all().map_err(|e| e.to_string())?;
        monitors
            .iter()
            .map(|m| {
                all.iter()
                    .find(|x| x.x().ok() == Some(m.x) && x.y().ok() == Some(m.y))
                    .cloned()
                    .map(|monitor| Capturer { monitor })
                    .ok_or_else(|| format!("找不到位于 ({}, {}) 的屏幕", m.x, m.y))
            })
            .collect()
    }

    pub fn capture_all(capturers: &[&Capturer]) -> Vec<Result<Shot>> {
        capturers
            .iter()
            .map(|c| {
                let img = c.monitor.capture_image().map_err(|e| e.to_string())?;
                let (width, height) = img.dimensions();
                Ok(Shot { width, height, stride: width * 4, bgra: false, data: Data(img.into_raw()) })
            })
            .collect()
    }
}
