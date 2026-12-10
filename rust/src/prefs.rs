//! 用户设置。macOS 上存在 NSUserDefaults 里，键名和 Swift 版相同，替换后原来的设置继续有效。

use std::path::PathBuf;

const FOLDER_KEY: &str = "saveFolder";

pub fn save_folder() -> PathBuf {
    if let Some(p) = store::string(FOLDER_KEY) {
        return PathBuf::from(p);
    }
    default_folder()
}

pub fn set_save_folder(p: &std::path::Path) {
    store::set_string(FOLDER_KEY, &p.to_string_lossy());
}

fn default_folder() -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default();
    PathBuf::from(home).join("Pictures").join("截图")
}

pub fn numbers(key: &str) -> Option<Vec<f64>> {
    store::numbers(key)
}

pub fn set_numbers(key: &str, v: Option<&[f64]>) {
    match v {
        Some(v) => store::set_numbers(key, v),
        None => store::remove(key),
    }
}

/// 开发版用独立的包名，默认快捷键也不同，避免和已安装的版本抢快捷键
pub fn is_dev() -> bool {
    use std::sync::OnceLock;
    static DEV: OnceLock<bool> = OnceLock::new();
    *DEV.get_or_init(|| store::bundle_id().is_none_or(|id| id.ends_with(".dev")))
}

#[cfg(target_os = "macos")]
mod store {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSArray, NSBundle, NSNumber, NSString, NSUserDefaults};

    fn defaults() -> Retained<NSUserDefaults> {
        NSUserDefaults::standardUserDefaults()
    }

    pub fn bundle_id() -> Option<String> {
        NSBundle::mainBundle().bundleIdentifier().map(|s| s.to_string())
    }

    pub fn string(key: &str) -> Option<String> {
        defaults().stringForKey(&NSString::from_str(key)).map(|s| s.to_string())
    }

    pub fn set_string(key: &str, v: &str) {
        unsafe { defaults().setObject_forKey(Some(&NSString::from_str(v)), &NSString::from_str(key)) };
    }

    pub fn numbers(key: &str) -> Option<Vec<f64>> {
        let arr = defaults().arrayForKey(&NSString::from_str(key))?;
        let mut out = Vec::new();
        for item in arr.iter() {
            if let Some(n) = item.downcast_ref::<NSNumber>() {
                out.push(n.as_f64());
            } else if let Some(s) = item.downcast_ref::<NSString>() {
                out.push(s.to_string().parse().ok()?);
            } else {
                return None;
            }
        }
        Some(out)
    }

    pub fn set_numbers(key: &str, v: &[f64]) {
        let nums: Vec<Retained<NSNumber>> = v
            .iter()
            .map(|x| if x.fract() == 0.0 { NSNumber::new_i64(*x as i64) } else { NSNumber::new_f64(*x) })
            .collect();
        let arr = NSArray::from_retained_slice(&nums);
        let obj: &AnyObject = &arr;
        unsafe { defaults().setObject_forKey(Some(obj), &NSString::from_str(key)) };
    }

    pub fn remove(key: &str) {
        defaults().removeObjectForKey(&NSString::from_str(key));
    }
}

#[cfg(not(target_os = "macos"))]
mod store {
    //! 其他平台存成简单的文本文件，每行“键=值1,值2”
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_default();
        base.join("jietu").join("prefs.txt")
    }

    fn load() -> BTreeMap<String, String> {
        std::fs::read_to_string(path())
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
            .collect()
    }

    fn save(m: &BTreeMap<String, String>) {
        let p = path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let s: String = m.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
        let _ = std::fs::write(p, s);
    }

    pub fn bundle_id() -> Option<String> {
        if cfg!(debug_assertions) { None } else { Some("com.fuyingdi.jietu".into()) }
    }

    pub fn string(key: &str) -> Option<String> {
        load().get(key).cloned()
    }

    pub fn set_string(key: &str, v: &str) {
        let mut m = load();
        m.insert(key.into(), v.into());
        save(&m);
    }

    pub fn numbers(key: &str) -> Option<Vec<f64>> {
        load().get(key)?.split(',').map(|x| x.parse().ok()).collect()
    }

    pub fn set_numbers(key: &str, v: &[f64]) {
        let mut m = load();
        m.insert(key.into(), v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(","));
        save(&m);
    }

    pub fn remove(key: &str) {
        let mut m = load();
        m.remove(key);
        save(&m);
    }
}
