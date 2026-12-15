//! 菜单栏图标和菜单

use tray_icon::menu::accelerator::{Accelerator, Code, Modifiers};
use tray_icon::menu::{Menu, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder};

use crate::hotkeys::Action;

pub const REGION: &str = "region";
pub const FULL_SCREEN: &str = "fullScreen";
pub const CONTINUOUS: &str = "continuous";
pub const OPEN_FOLDER: &str = "openFolder";
pub const SETTINGS: &str = "settings";
pub const UPDATE: &str = "update";
pub const QUIT: &str = "quit";

pub struct Tray {
    _icon: TrayIcon,
    region: MenuItem,
    full_screen: MenuItem,
    continuous: MenuItem,
    update: MenuItem,
}

impl Tray {
    pub fn new() -> Result<Tray, String> {
        let region = MenuItem::with_id(REGION, "区域截图", true, None);
        let full_screen = MenuItem::with_id(FULL_SCREEN, "全屏截图", true, None);
        let continuous = MenuItem::with_id(CONTINUOUS, "连续截图", true, None);
        let open = MenuItem::with_id(OPEN_FOLDER, "打开截图文件夹", true, None);
        let settings =
            MenuItem::with_id(SETTINGS, "设置…", true, Some(Accelerator::new(Modifiers::META, Code::Comma)));
        let update = MenuItem::with_id(UPDATE, "检查更新…", true, None);
        let quit = MenuItem::with_id(QUIT, "退出", true, Some(Accelerator::new(Modifiers::META, Code::KeyQ)));
        let menu = Menu::new();
        menu.append_items(&[
            &region,
            &full_screen,
            &continuous,
            &PredefinedMenuItem::separator(),
            &open,
            &settings,
            &update,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .map_err(|e| e.to_string())?;

        let mut builder = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("截图");
        if let Some((w, h, rgba)) = crate::platform::symbol_image("scissors", 13.0, 2.0) {
            if let Ok(icon) = tray_icon::Icon::from_rgba_with_scale(rgba, w, h, 2.0) {
                builder = builder.with_icon(icon).with_icon_as_template(true);
            }
        } else {
            builder = builder.with_title("截图");
        }
        let icon = builder.build().map_err(|e| e.to_string())?;
        let tray = Tray { _icon: icon, region, full_screen, continuous, update };
        tray.update(false);
        Ok(tray)
    }

    pub fn set_update(&self, state: &crate::update::State) {
        let (text, enabled) = state.menu_label();
        self.update.set_text(text);
        self.update.set_enabled(enabled);
    }

    /// 菜单里显示当前快捷键；连续截图进行中时显示“结束连续截图”
    pub fn update(&self, continuous_active: bool) {
        for (item, action) in
            [(&self.region, Action::Region), (&self.full_screen, Action::FullScreen), (&self.continuous, Action::Continuous)]
        {
            let _ = item.set_accelerator(action.key().and_then(|k| k.accelerator()));
        }
        self.continuous.set_text(if continuous_active { "结束连续截图" } else { "连续截图" });
    }
}

pub fn id_is(id: &MenuId, name: &str) -> bool {
    id.0 == name
}
