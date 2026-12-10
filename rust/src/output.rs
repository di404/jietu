//! 复制到剪贴板、保存到截图文件夹

use std::path::{Path, PathBuf};

use crate::capture::Image;

pub fn stamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H.%M.%S").to_string()
}

/// 保存到截图文件夹，返回文件路径。文件在后台线程写入。
pub fn save_to_folder(img: &Image) -> PathBuf {
    let folder = crate::prefs::save_folder();
    let _ = std::fs::create_dir_all(&folder);
    let base = format!("截图 {}", stamp());
    let mut path = folder.join(format!("{base}.png"));
    let mut i = 2;
    while path.exists() {
        path = folder.join(format!("{base} ({i}).png"));
        i += 1;
    }
    write(img, &path);
    path
}

/// 在后台线程编码并写入 PNG
pub fn write(img: &Image, path: &Path) {
    let img = SendImage(img.clone());
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let img = img;
        match png_data(&img.0) {
            Some(data) => {
                if let Err(e) = std::fs::write(&path, data) {
                    crate::log::write(&format!("写入 {} 失败：{e}", path.display()));
                }
            }
            None => crate::log::write(&format!("编码 {} 失败", path.display())),
        }
    });
}

struct SendImage(Image);
// 图片数据和色彩空间都是只读的，可以交给其他线程
unsafe impl Send for SendImage {}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::AnyThread;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeTIFF};
    use objc2_core_foundation::{CFData, CFRetained};
    use objc2_core_graphics::{
        CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
        kCGColorSpaceSRGB,
    };
    use objc2_foundation::{NSData, NSDictionary};

    use crate::capture::Image;

    pub fn cg_image(img: &Image) -> Option<CFRetained<CGImage>> {
        let data = CFData::from_bytes(&img.rgba);
        let provider = CGDataProvider::with_cf_data(Some(&data))?;
        let cs = img.cs.clone().or_else(|| CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })))?;
        let info = CGImageByteOrderInfo::Order32Big.0 | CGImageAlphaInfo::NoneSkipLast.0;
        unsafe {
            CGImage::new(
                img.width as usize,
                img.height as usize,
                8,
                32,
                img.width as usize * 4,
                Some(&cs),
                objc2_core_graphics::CGBitmapInfo(info),
                Some(&provider),
                std::ptr::null(),
                false,
                CGColorRenderingIntent::RenderingIntentDefault,
            )
        }
    }

    fn rep(img: &Image) -> Option<Retained<NSBitmapImageRep>> {
        let cg = cg_image(img)?;
        Some(NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &cg))
    }

    fn png(rep: &NSBitmapImageRep) -> Option<Retained<NSData>> {
        unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }
    }

    pub fn png_data(img: &Image) -> Option<Vec<u8>> {
        objc2::rc::autoreleasepool(|_| Some(png(&*rep(img)?)?.to_vec()))
    }

    /// 同时放 PNG 和 TIFF，兼容只认其中一种的应用
    pub fn copy(img: &Image) -> bool {
        objc2::rc::autoreleasepool(|_| {
            let Some(rep) = rep(img) else { return false };
            let pb = NSPasteboard::generalPasteboard();
            pb.clearContents();
            let mut ok = false;
            if let Some(d) = png(&rep) {
                ok |= pb.setData_forType(Some(&d), unsafe { NSPasteboardTypePNG });
            }
            if let Some(d) = rep.TIFFRepresentation() {
                ok |= pb.setData_forType(Some(&d), unsafe { NSPasteboardTypeTIFF });
            }
            ok
        })
    }

    pub fn copy_text(s: &str) {
        let pb = NSPasteboard::generalPasteboard();
        pb.clearContents();
        pb.setString_forType(&objc2_foundation::NSString::from_str(s), unsafe { objc2_app_kit::NSPasteboardTypeString });
    }
}

#[cfg(target_os = "macos")]
pub use mac::{copy, copy_text};
#[cfg(target_os = "macos")]
use mac::png_data;

#[cfg(not(target_os = "macos"))]
fn png_data(img: &Image) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, img.width, img.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().ok()?;
        w.write_image_data(&img.rgba).ok()?;
    }
    Some(out)
}

#[cfg(not(target_os = "macos"))]
pub fn copy(img: &Image) -> bool {
    let data = arboard::ImageData {
        width: img.width as usize,
        height: img.height as usize,
        bytes: std::borrow::Cow::Borrowed(&img.rgba),
    };
    arboard::Clipboard::new().and_then(|mut c| c.set_image(data)).is_ok()
}

#[cfg(not(target_os = "macos"))]
pub fn copy_text(s: &str) {
    let _ = arboard::Clipboard::new().and_then(|mut c| c.set_text(s));
}
