//! 从系统读取字体交给 egui。字体文件很大，用内存映射而不是读进内存。

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

/// 界面里用到的几种字重
pub const MEDIUM: &str = "medium";
pub const SEMIBOLD: &str = "semibold";

struct Face {
    path: std::path::PathBuf,
    /// 字体集里按 PostScript 名称找字形；为空时用第 0 个
    postscript: &'static str,
}

#[cfg(target_os = "macos")]
fn faces() -> Vec<(&'static str, Face)> {
    let ping = |weight: &'static str| {
        let name = match weight {
            "regular" => "PingFangSC-Regular",
            "medium" => "PingFangSC-Medium",
            _ => "PingFangSC-Semibold",
        };
        mac_font_path(name).map(|path| Face { path, postscript: name })
    };
    let mut out = Vec::new();
    for w in ["regular", MEDIUM, SEMIBOLD] {
        match ping(w) {
            Some(f) => out.push((w, f)),
            None => out.push((
                w,
                Face { path: "/System/Library/Fonts/Hiragino Sans GB.ttc".into(), postscript: "" },
            )),
        }
    }
    out.push(("mono", Face { path: "/System/Library/Fonts/SFNSMono.ttf".into(), postscript: "" }));
    // 苹方里没有 ⌃⌥⇧⌘ 这些键盘符号，从系统字体和符号字体里补
    out.push(("sf", Face { path: "/System/Library/Fonts/SFNS.ttf".into(), postscript: "" }));
    out.push(("symbols", Face { path: "/System/Library/Fonts/Apple Symbols.ttf".into(), postscript: "" }));
    out
}

#[cfg(target_os = "macos")]
fn mac_font_path(name: &str) -> Option<std::path::PathBuf> {
    use objc2_core_foundation::{CFString, CFURL};
    use objc2_core_text::{CTFont, kCTFontURLAttribute};
    let font = unsafe { CTFont::with_name(&CFString::from_str(name), 12.0, std::ptr::null()) };
    let url = unsafe { font.attribute(kCTFontURLAttribute) }?;
    url.downcast::<CFURL>().ok()?.to_file_path()
}

#[cfg(target_os = "windows")]
fn faces() -> Vec<(&'static str, Face)> {
    let f = |p: &str| Face { path: p.into(), postscript: "" };
    vec![
        ("regular", f(r"C:\Windows\Fonts\msyh.ttc")),
        (MEDIUM, f(r"C:\Windows\Fonts\msyh.ttc")),
        (SEMIBOLD, f(r"C:\Windows\Fonts\msyhbd.ttc")),
        ("mono", f(r"C:\Windows\Fonts\consola.ttf")),
    ]
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn faces() -> Vec<(&'static str, Face)> {
    let cjk = ["/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
        .unwrap_or("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf");
    let f = |p: &str| Face { path: p.into(), postscript: "" };
    vec![("regular", f(cjk)), (MEDIUM, f(cjk)), (SEMIBOLD, f(cjk)), ("mono", f("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"))]
}

/// 映射一次，所有窗口的 egui 共用同一份字体数据
pub fn definitions() -> FontDefinitions {
    use std::collections::HashMap;
    use std::sync::OnceLock;
    static CACHE: OnceLock<FontDefinitions> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let mut maps: HashMap<std::path::PathBuf, Arc<memmap2::Mmap>> = HashMap::new();
            let mut defs = FontDefinitions::empty();
            for (key, face) in faces() {
                let map = match maps.get(&face.path) {
                    Some(m) => m.clone(),
                    None => {
                        let Some(m) = std::fs::File::open(&face.path)
                            .ok()
                            .and_then(|f| unsafe { memmap2::Mmap::map(&f) }.ok())
                        else {
                            crate::log::write(&format!("读不到字体 {}", face.path.display()));
                            continue;
                        };
                        let m = Arc::new(m);
                        maps.insert(face.path.clone(), m.clone());
                        m
                    }
                };
                let index = face_index(&map, face.postscript);
                let blob: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(MapRef(map));
                defs.font_data.insert(key.into(), Arc::new(FontData::from_blob(blob, index)));
            }
            let has = |k: &str| defs.font_data.contains_key(k);
            let chain = |first: &str| -> Vec<String> {
                [first, "regular", "sf", "symbols"].iter().filter(|k| has(k)).map(|k| k.to_string()).collect()
            };
            let prop = chain("regular");
            let mono = chain("mono");
            let medium = chain(MEDIUM);
            let semibold = chain(SEMIBOLD);
            defs.families.insert(FontFamily::Proportional, prop);
            defs.families.insert(FontFamily::Monospace, mono);
            defs.families.insert(FontFamily::Name(MEDIUM.into()), medium);
            defs.families.insert(FontFamily::Name(SEMIBOLD.into()), semibold);
            defs
        })
        .clone()
}

struct MapRef(Arc<memmap2::Mmap>);

impl AsRef<[u8]> for MapRef {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// 在字体集（.ttc）里按 PostScript 名称找到字形的序号
fn face_index(data: &[u8], postscript: &str) -> u32 {
    use skrifa::MetadataProvider;
    use skrifa::raw::FileRef;
    if postscript.is_empty() {
        return 0;
    }
    let Ok(FileRef::Collection(c)) = FileRef::new(data) else { return 0 };
    for i in 0..c.len() {
        let Ok(font) = c.get(i) else { continue };
        let name = font.localized_strings(skrifa::string::StringId::POSTSCRIPT_NAME).english_or_first();
        if name.is_some_and(|n| n.chars().eq(postscript.chars())) {
            return i;
        }
    }
    0
}

pub fn medium(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name(MEDIUM.into()))
}

pub fn semibold(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

pub fn regular(size: f32) -> egui::FontId {
    egui::FontId::proportional(size)
}
