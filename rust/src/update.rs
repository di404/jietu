//! 检查 GitHub 上的新版本。macOS 上可以直接下载并替换自己，其他平台打开下载页面。

use std::time::Duration;

const FEED: &str = "https://api.github.com/repos/di404/jietu/releases/latest";
pub const RELEASE_PAGE: &str = "https://github.com/di404/jietu/releases/latest";
/// 启动后过一会儿再检查，不和启动抢资源
pub const FIRST_CHECK: Duration = Duration::from_secs(10);
pub const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 3600);
const NOTIFIED_KEY: &str = "updateNotifiedVersion";

/// 能不能在软件里直接完成更新
pub const CAN_INSTALL: bool = cfg!(target_os = "macos");

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    pub fn parse(s: &str) -> Option<Version> {
        let mut it = s.trim().trim_start_matches('v').split('.').map(|x| x.parse().ok());
        let v = Version(it.next()??, it.next()??, it.next()??);
        it.next().is_none().then_some(v)
    }

    pub fn current() -> Version {
        Version::parse(env!("CARGO_PKG_VERSION")).expect("版本号格式不对")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    /// 发布说明里的要点，每条一行
    pub notes: String,
    /// macOS 安装包的下载地址
    asset: Option<String>,
}

impl Release {
    fn parse(json: &[u8]) -> Result<Release, String> {
        let v: serde_json::Value = serde_json::from_slice(json).map_err(|e| format!("版本信息格式不对：{e}"))?;
        let version = v["tag_name"].as_str().and_then(Version::parse).ok_or("版本信息里没有可识别的版本号")?;
        let notes: Vec<String> = v["body"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.strip_prefix("- "))
            .map(|l| format!("• {}", l.trim().replace("**", "").replace('`', "")))
            .collect();
        let asset = v["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|a| a["name"].as_str().is_some_and(|n| n.ends_with("-macos-universal.zip")))
            .and_then(|a| a["browser_download_url"].as_str())
            .map(String::from);
        Ok(Release { version, notes: notes.join("\n"), asset })
    }

    /// 每个新版本只主动提示一次
    pub fn first_notice(&self) -> bool {
        let v = self.version;
        let v = [v.0 as f64, v.1 as f64, v.2 as f64];
        if crate::prefs::numbers(NOTIFIED_KEY).as_deref() == Some(&v) {
            return false;
        }
        crate::prefs::set_numbers(NOTIFIED_KEY, Some(&v));
        true
    }
}

/// 更新进行到哪一步
pub enum State {
    Idle,
    Checking,
    Available(Release),
    Downloading(Release),
    /// 新版本已经下载并验证过，重新打开就生效
    Ready(Staged),
}

impl State {
    /// 菜单项的文字，以及能不能点
    pub fn menu_label(&self) -> (String, bool) {
        match self {
            State::Idle => ("检查更新…".into(), true),
            State::Checking => ("正在检查更新…".into(), false),
            State::Available(r) => (format!("更新到 {}…", r.version), true),
            State::Downloading(r) => (format!("正在下载 {}…", r.version), false),
            State::Ready(_) => ("重新打开以完成更新".into(), true),
        }
    }
}

/// 开发版可以用 `--feed <地址>` 换成自己准备的版本信息，用来测试更新流程
fn feed() -> String {
    if crate::prefs::is_dev()
        && let Some(u) = std::env::args().skip_while(|a| a != "--feed").nth(1)
    {
        return u;
    }
    FEED.into()
}

/// 查最新版本；已经是最新时返回 None。会阻塞，放在后台线程里调用。
pub fn check() -> Result<Option<Release>, String> {
    let r = Release::parse(&fetch(&feed())?)?;
    Ok((r.version > Version::current()).then_some(r))
}

#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(not(target_os = "macos"))]
pub use other::*;

#[cfg(target_os = "macos")]
mod mac {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::mpsc;

    use block2::RcBlock;
    use objc2_foundation::{
        NSBundle, NSData, NSError, NSHTTPURLResponse, NSString, NSURL, NSURLRequest, NSURLRequestCachePolicy,
        NSURLResponse, NSURLSession,
    };

    use super::Release;

    /// 用系统的网络功能下载，会跟随系统代理设置
    pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
        let u = NSURL::URLWithString(&NSString::from_str(url)).ok_or("下载地址无效")?;
        // 这里的 30 秒是指一直收不到数据的时间，不是总时长
        let req = NSURLRequest::requestWithURL_cachePolicy_timeoutInterval(
            &u,
            NSURLRequestCachePolicy::ReloadIgnoringLocalCacheData,
            30.0,
        );
        let (tx, rx) = mpsc::channel();
        let done = RcBlock::new(move |data: *mut NSData, resp: *mut NSURLResponse, err: *mut NSError| {
            let (data, resp, err) = unsafe { (data.as_ref(), resp.as_ref(), err.as_ref()) };
            let status = resp.and_then(|r| r.downcast_ref::<NSHTTPURLResponse>()).map_or(200, |r| r.statusCode());
            let _ = tx.send(match (data, err) {
                (_, Some(e)) => Err(e.localizedDescription().to_string()),
                _ if !(200..300).contains(&status) => Err(format!("服务器返回了错误 {status}")),
                (Some(d), None) => Ok(d.to_vec()),
                (None, None) => Err("没有收到数据".into()),
            });
        });
        unsafe { NSURLSession::sharedSession().dataTaskWithRequest_completionHandler(&req, &done) }.resume();
        rx.recv().map_err(|_| "下载中断了".to_string())?
    }

    /// 准备好的新版本，和正在运行的应用在同一个文件夹里，替换时只需要改名
    pub struct Staged {
        dir: PathBuf,
        app: PathBuf,
        target: PathBuf,
    }

    fn run(cmd: &mut Command) -> Result<String, String> {
        let out = cmd.output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }

    /// 应用签名里的“指定要求”。系统靠它判断更新前后是不是同一个应用，屏幕录制权限也跟着它走。
    fn requirement(app: &Path) -> Result<String, String> {
        run(Command::new("/usr/bin/codesign").args(["-d", "-r-"]).arg(app))?
            .lines()
            .find_map(|l| l.trim_start_matches("# ").strip_prefix("designated => ").map(String::from))
            .ok_or_else(|| "读不到当前版本的签名".into())
    }

    /// 下载、解压并验证新版本。会阻塞，放在后台线程里调用。
    pub fn download(release: &Release) -> Result<Staged, String> {
        let url = release.asset.as_deref().ok_or("这个版本没有提供 macOS 安装包。")?;
        let target = PathBuf::from(NSBundle::mainBundle().bundlePath().to_string());
        let parent = target.parent().filter(|_| target.extension().is_some_and(|e| e == "app")).ok_or("找不到应用所在的文件夹。")?;
        let dir = parent.join(format!(".{}.update", target.file_stem().unwrap_or_default().to_string_lossy()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).map_err(|e| format!("没办法在“{}”里写入文件（{e}）。", parent.display()))?;
        let staged = stage(url, &dir).map(|app| Staged { dir: dir.clone(), app, target: target.clone() });
        if staged.is_err() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        staged
    }

    fn stage(url: &str, dir: &Path) -> Result<PathBuf, String> {
        let zip = dir.join("update.zip");
        std::fs::write(&zip, fetch(url)?).map_err(|e| format!("保存安装包失败：{e}"))?;
        let out = dir.join("new");
        run(Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(&zip).arg(&out)).map_err(|e| format!("解压失败：{e}"))?;
        let _ = std::fs::remove_file(&zip);
        let app = std::fs::read_dir(&out)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "app"))
            .ok_or("安装包里没有找到应用。")?;
        let req = requirement(&PathBuf::from(NSBundle::mainBundle().bundlePath().to_string()))?;
        run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(format!("-R={req}")).arg(&app))
            .map_err(|e| {
                crate::log::write(&format!("新版本签名验证失败：{e}"));
                "新版本的签名和当前版本不一致，为了安全没有安装。请到下载页面手动更新。".to_string()
            })?;
        Ok(app)
    }

    impl Staged {
        /// 换成新版本。中途失败时把旧版本放回去。
        /// 成功后等当前程序退出，再清理旧版本；`reopen` 表示清理前先打开新版本。
        pub fn install(&self, reopen: bool) -> Result<(), String> {
            let old = self.dir.join("old.app");
            std::fs::rename(&self.target, &old).map_err(|e| format!("移走旧版本失败：{e}"))?;
            if let Err(e) = std::fs::rename(&self.app, &self.target) {
                let _ = std::fs::rename(&old, &self.target);
                return Err(format!("放入新版本失败：{e}"));
            }
            // 旧进程刚退出时系统可能还以为它在运行，普通的 open 会转给它而失败（-600），所以用 -n 明确启动新进程
            let script = r#"while kill -0 "$1" 2>/dev/null; do sleep 0.1; done
[ "$4" = 1 ] && open -n "$2"
rm -rf "$3""#;
            Command::new("/bin/sh")
                .args(["-c", script, "sh", &std::process::id().to_string()])
                .arg(&self.target)
                .arg(&self.dir)
                .arg(if reopen { "1" } else { "0" })
                .spawn()
                .map_err(|e| format!("新版本已经装好，但没能自动重新打开：{e}"))?;
            Ok(())
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod other {
    use super::Release;

    /// 这些平台目前不能在软件里直接替换，不会有准备好的版本
    pub enum Staged {}

    impl Staged {
        pub fn install(&self, _reopen: bool) -> Result<(), String> {
            match *self {}
        }
    }

    pub fn download(_release: &Release) -> Result<Staged, String> {
        Err("这个系统上需要到下载页面手动更新。".into())
    }

    /// Windows 10 以上和主流 Linux 桌面都自带 curl
    pub fn fetch(url: &str) -> Result<Vec<u8>, String> {
        let mut cmd = std::process::Command::new("curl");
        cmd.args(["-fsSL", "--connect-timeout", "30", "-A", "Jietu", url]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW，不弹出控制台窗口
            cmd.creation_flags(0x0800_0000);
        }
        let out = cmd.output().map_err(|e| e.to_string())?;
        if out.status.success() { Ok(out.stdout) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_order() {
        let v = |s| Version::parse(s).unwrap();
        assert!(v("v0.10.0") > v("0.9.9"));
        assert_eq!(v("v1.2.3").to_string(), "1.2.3");
        assert_eq!(Version::parse("v1.2"), None);
        assert_eq!(Version::parse("1.2.3-beta"), None);
    }

    #[test]
    fn release_json() {
        let json = r#"{"tag_name":"v0.3.0","body":"说明：\n\n- **甲**改进\n- 乙\n\n```\nxattr\n```",
            "assets":[{"name":"Jietu-0.3.0-linux-x64.tar.gz","browser_download_url":"l"},
                      {"name":"Jietu-0.3.0-macos-universal.zip","browser_download_url":"m"}]}"#;
        let r = Release::parse(json.as_bytes()).unwrap();
        assert_eq!(r.version, Version(0, 3, 0));
        assert_eq!(r.notes, "• 甲改进\n• 乙");
        assert_eq!(r.asset.as_deref(), Some("m"));
        assert!(Release::parse(b"{}").is_err());
    }
}
