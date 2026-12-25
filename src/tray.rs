use std::sync::Arc;

use anyhow::Result;
use tray_icon::menu::{
    CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};
use winit::event_loop::EventLoopProxy;

use crate::UserEvent;
use crate::autostart;
use crate::i18n::{self, Key, t};
use crate::launchers::Launcher;

pub struct Tray {
    icon: TrayIcon,
    autostart_item: CheckMenuItem,
    hardware_item: CheckMenuItem,
    autostart_checked: bool,
    hardware_checked: bool,
}

/// 构建菜单时创建的条目句柄，刷新菜单后需要保留当前勾选状态对应的句柄。
struct MenuParts {
    menu: Menu,
    autostart_item: CheckMenuItem,
    hardware_item: CheckMenuItem,
}

impl Tray {
    pub fn set_autostart_checked(&mut self, checked: bool) {
        self.autostart_checked = checked;
        self.autostart_item.set_checked(checked);
    }

    pub fn set_hardware_checked(&mut self, checked: bool) {
        self.hardware_checked = checked;
        self.hardware_item.set_checked(checked);
    }

    pub fn refresh_tooltip(&self) {
        let _ = self.icon.set_tooltip(Some(t(Key::TrayTooltip)));
    }

    pub fn refresh_menu(&mut self, launchers: &[Launcher]) -> Result<()> {
        let parts = build_menu(launchers, self.autostart_checked, self.hardware_checked)?;
        self.autostart_item = parts.autostart_item;
        self.hardware_item = parts.hardware_item;
        self.icon.set_menu(Some(Box::new(parts.menu)));
        Ok(())
    }
}

fn build_menu(
    launchers: &[Launcher],
    autostart_checked: bool,
    hardware_checked: bool,
) -> Result<MenuParts> {
    let region = MenuItem::with_id("region", t(Key::TrayRegion), true, None);
    let full = MenuItem::with_id("full", t(Key::TrayFull), true, None);
    let whiteboard = MenuItem::with_id("whiteboard", t(Key::TrayWhiteboard), true, None);
    let hardware_item = CheckMenuItem::with_id("hardware", t(Key::TrayHardware), true, hardware_checked, None);
    let autostart_item = CheckMenuItem::with_id("autostart", t(Key::TrayAutostart), true, autostart_checked, None);
    let open_dir = MenuItem::with_id("open_dir", t(Key::TrayOpenDir), true, None);
    let quit = MenuItem::with_id("quit", t(Key::TrayQuit), true, None);

    let launcher_items: Vec<MenuItem> = if launchers.is_empty() {
        vec![MenuItem::with_id("launcher_empty", t(Key::TrayLauncherEmpty), false, None)]
    } else {
        launchers
            .iter()
            .enumerate()
            .map(|(index, launcher)| {
                MenuItem::with_id(format!("launch:{index}"), &launcher.name, true, None)
            })
            .collect()
    };
    let launcher_add = MenuItem::with_id("launcher_add", t(Key::TrayLauncherAdd), true, None);
    let launcher_separator = PredefinedMenuItem::separator();

    let remove_items: Vec<MenuItem> = launchers
        .iter()
        .enumerate()
        .map(|(index, launcher)| {
            MenuItem::with_id(
                format!("remove:{index}"),
                i18n::fmt(Key::TrayRemoveItem, &[&launcher.name]),
                true,
                None,
            )
        })
        .collect();
    let remove_refs: Vec<&dyn IsMenuItem> =
        remove_items.iter().map(|item| item as &dyn IsMenuItem).collect();
    let remove_menu = (!remove_items.is_empty())
        .then(|| Submenu::with_id_and_items("launcher_remove_menu", t(Key::TrayRemoveMenu), true, &remove_refs))
        .transpose()?;

    let lang_zh = CheckMenuItem::with_id("lang_zh", t(Key::LangZhItem), true, i18n::lang() == i18n::Lang::Zh, None);
    let lang_en = CheckMenuItem::with_id("lang_en", t(Key::LangEnItem), true, i18n::lang() == i18n::Lang::En, None);
    let lang_refs: Vec<&dyn IsMenuItem> = vec![&lang_zh, &lang_en];
    let lang_menu =
        Submenu::with_id_and_items("lang_menu", t(Key::LangMenu), true, &lang_refs)?;

    let mut launcher_refs: Vec<&dyn IsMenuItem> = launcher_items
        .iter()
        .map(|item| item as &dyn IsMenuItem)
        .collect();
    launcher_refs.push(&launcher_separator);
    launcher_refs.push(&launcher_add);
    if let Some(remove_menu) = &remove_menu {
        launcher_refs.push(remove_menu);
    }
    let launchers_menu =
        Submenu::with_id_and_items("launchers_menu", t(Key::TrayLaunchersMenu), true, &launcher_refs)?;

    let separator_a = PredefinedMenuItem::separator();
    let separator_b = PredefinedMenuItem::separator();
    let separator_c = PredefinedMenuItem::separator();
    let menu = Menu::with_items(&[
        &region,
        &full,
        &whiteboard,
        &hardware_item,
        &separator_a,
        &launchers_menu,
        &separator_b,
        &autostart_item,
        &open_dir,
        &lang_menu,
        &separator_c,
        &quit,
    ])?;

    Ok(MenuParts {
        menu,
        autostart_item,
        hardware_item,
    })
}

pub fn build(proxy: EventLoopProxy<UserEvent>, launchers: &[Launcher]) -> Result<Tray> {
    let autostart_checked = autostart::enabled();
    let parts = build_menu(launchers, autostart_checked, false)?;

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(parts.menu))
        .with_tooltip(t(Key::TrayTooltip))
        .with_icon(build_icon()?)
        .build()?;

    let tray_proxy = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        let _ = tray_proxy.send_event(UserEvent::Tray(event));
    }));

    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = proxy.send_event(UserEvent::Menu(event));
    })));

    Ok(Tray {
        icon: tray,
        autostart_item: parts.autostart_item,
        hardware_item: parts.hardware_item,
        autostart_checked,
        hardware_checked: false,
    })
}

const TRAY_ICON_SIZE: u32 = 32;
/// 图标按 32x32 的设计坐标绘制，再缩放到目标尺寸
const DESIGN_SIZE: f64 = 32.0;
const SUPERSAMPLE: u32 = 4;

/// 程序化绘制一枚工具箱图标，省去外部资源文件。
fn build_icon() -> Result<Icon> {
    let rgba = icon_rgba(TRAY_ICON_SIZE);
    Ok(Icon::from_rgba(rgba, TRAY_ICON_SIZE, TRAY_ICON_SIZE)?)
}

fn icon_rgba(size: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let scale = DESIGN_SIZE / size as f64;

    for py in 0..size {
        for px in 0..size {
            let mut weight = 0u32;
            let mut acc = [0u32; 3];

            for sy in 0..SUPERSAMPLE {
                for sx in 0..SUPERSAMPLE {
                    let x = (px as f64 + (sx as f64 + 0.5) / SUPERSAMPLE as f64) * scale;
                    let y = (py as f64 + (sy as f64 + 0.5) / SUPERSAMPLE as f64) * scale;
                    let (r, g, b, a) = sample(x, y);
                    let a = a as u32;
                    acc[0] += r as u32 * a;
                    acc[1] += g as u32 * a;
                    acc[2] += b as u32 * a;
                    weight += a;
                }
            }

            let samples = SUPERSAMPLE * SUPERSAMPLE;
            let index = ((py * size + px) * 4) as usize;
            let divisor = weight.max(1);
            rgba[index] = (acc[0] / divisor) as u8;
            rgba[index + 1] = (acc[1] / divisor) as u8;
            rgba[index + 2] = (acc[2] / divisor) as u8;
            rgba[index + 3] = (weight / samples) as u8;
        }
    }

    rgba
}

fn sample(x: f64, y: f64) -> (u8, u8, u8, u8) {
    if !inside_round_rect(x, y, 1.0, 1.0, 31.0, 31.0, 7.0) {
        return (0, 0, 0, 0);
    }

    let t = ((y - 1.0) / 30.0).clamp(0.0, 1.0);
    let bg = lerp((64, 140, 255), (37, 90, 210), t);

    // 箱体、提手（提手是中空的圆弧，与箱盖连成一体）
    let body = inside_round_rect(x, y, 4.5, 12.0, 27.5, 27.0, 2.8);
    let handle_outer = inside_round_rect(x, y, 9.5, 4.5, 22.5, 13.5, 3.2);
    let handle_inner = inside_round_rect(x, y, 12.4, 7.2, 19.6, 12.4, 2.0);
    let handle = handle_outer && !handle_inner;

    // 箱盖与箱身之间的缝
    let seam = y > 16.2 && y < 17.1 && x > 5.8 && x < 26.2;
    // 中央锁扣及其上的小搭扣
    let latch = inside_round_rect(x, y, 13.6, 15.0, 18.4, 18.6, 1.0);
    let latch_detail = inside_round_rect(x, y, 15.2, 16.2, 16.8, 17.6, 0.5);

    if latch_detail && (body || handle) {
        return (245, 249, 255, 255);
    }
    if (body || handle) && !seam && !latch {
        return (245, 249, 255, 255);
    }

    (bg.0, bg.1, bg.2, 255)
}

fn inside_round_rect(x: f64, y: f64, x0: f64, y0: f64, x1: f64, y1: f64, r: f64) -> bool {
    let cx = x.clamp(x0 + r, x1 - r);
    let cy = y.clamp(y0 + r, y1 - r);
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= r * r
}

fn lerp(from: (u8, u8, u8), to: (u8, u8, u8), t: f64) -> (u8, u8, u8) {
    let mix = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * t).round() as u8;
    (mix(from.0, to.0), mix(from.1, to.1), mix(from.2, to.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_transparent_corners_and_opaque_center() {
        let rgba = icon_rgba(TRAY_ICON_SIZE);
        assert_eq!(rgba.len(), (TRAY_ICON_SIZE * TRAY_ICON_SIZE * 4) as usize);

        // 四角圆角处透明
        for (x, y) in [
            (0, 0),
            (TRAY_ICON_SIZE - 1, 0),
            (0, TRAY_ICON_SIZE - 1),
            (TRAY_ICON_SIZE - 1, TRAY_ICON_SIZE - 1),
        ] {
            let index = ((y * TRAY_ICON_SIZE + x) * 4 + 3) as usize;
            assert_eq!(rgba[index], 0, "角点 ({x},{y}) 应当透明");
        }

        // 中心落在箱体锁扣上，完全不透明
        let index = ((16 * TRAY_ICON_SIZE + 16) * 4 + 3) as usize;
        assert_eq!(rgba[index], 255);
    }

    /// 图标改动后运行 `cargo test generate_app_icon -- --ignored` 重新生成 exe 图标。
    #[test]
    #[ignore = "生成 assets/toolbox.ico"]
    fn generate_app_icon() {
        use image::ExtendedColorType;
        use image::codecs::ico::{IcoEncoder, IcoFrame};

        let sizes = [16u32, 20, 24, 32, 40, 48, 64, 128, 256];
        let frames: Vec<IcoFrame<'_>> = sizes
            .iter()
            .map(|&size| {
                IcoFrame::as_png(&icon_rgba(size), size, size, ExtendedColorType::Rgba8)
                    .expect("编码 PNG 图标帧失败")
            })
            .collect();

        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
        std::fs::create_dir_all(&assets).expect("创建 assets 目录");
        let path = assets.join("toolbox.ico");
        let file = std::fs::File::create(&path).expect("创建 ico 文件");
        IcoEncoder::new(std::io::BufWriter::new(file))
            .encode_images(&frames)
            .expect("写入 ico 失败");
        println!("wrote {}", path.display());
    }
}
