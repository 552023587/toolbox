//! 中英双语静态文案表：默认中文；环境变量 TOOLBOX_LANG（zh/en）或配置文件可覆盖，
//! 运行期可通过托盘“语言”子菜单切换并持久化到 `%APPDATA%`（或 XDG）配置文件。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Zh,
    En,
}

const ZH: u8 = 0;
const EN: u8 = 1;

static LANG: AtomicU8 = AtomicU8::new(ZH);

pub fn lang() -> Lang {
    match LANG.load(Ordering::Relaxed) {
        EN => Lang::En,
        _ => Lang::Zh,
    }
}

pub fn settings_path() -> PathBuf {
    dirs::config_dir()
        .or_else(dirs::data_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Toolbox")
        .join("settings.txt")
}

/// 启动时解析一次语言：环境变量 > 配置文件 > 默认中文。
pub fn init() {
    if let Ok(value) = std::env::var("TOOLBOX_LANG") {
        match value.trim().to_lowercase().as_str() {
            "en" => LANG.store(EN, Ordering::Relaxed),
            "zh" => LANG.store(ZH, Ordering::Relaxed),
            _ => {}
        }
        return;
    }
    if let Ok(content) = std::fs::read_to_string(settings_path()) {
        for line in content.lines() {
            if let Some(value) = line.strip_prefix("lang=") {
                match value.trim() {
                    "en" => LANG.store(EN, Ordering::Relaxed),
                    "zh" => LANG.store(ZH, Ordering::Relaxed),
                    _ => {}
                }
                break;
            }
        }
    }
}

/// 切换语言并持久化到配置文件。
pub fn set_lang(value: Lang) {
    LANG.store(if value == Lang::En { EN } else { ZH }, Ordering::Relaxed);
    let path = settings_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&path, format!("lang={}\n", if value == Lang::En { "en" } else { "zh" }));
}

/// 用户可见文案的键。控制台日志和测试文案不在双语范围内。
#[allow(dead_code)]
pub enum Key {
    AppName,
    TrayRegion,
    TrayFull,
    TrayWhiteboard,
    TrayHardware,
    TrayAutostart,
    TrayOpenDir,
    TrayQuit,
    TrayLauncherEmpty,
    TrayLauncherAdd,
    TrayRemoveItem,
    TrayRemoveMenu,
    TrayLaunchersMenu,
    TrayTooltip,
    LangMenu,
    LangZhItem,
    LangEnItem,
    TitleCapture,
    TitleMonitor,
    SaveTitle,
    PickerTitle,
    FilterPng,
    FilterExe,
    FilterAll,
    NameShot,
    NameOcr,
    GlyphOcr,
    MetricDiskTemp,
    MetricCpuTemp,
    MetricGpuTemp,
    MetricMemUsage,
    MetricGpuUsage,
    MetricCpuUsage,
    ErrRegionFailed,
    ErrFullFailed,
    ErrAutostartFailed,
    ErrAddLauncher,
    ErrSaveLauncher,
    ErrOpenPicker,
    ErrLaunchFailed,
    ErrOpenWhiteboard,
    ErrOpenMonitor,
    ErrSaveFailed,
    ErrSaveBothFailed,
    ErrSavedCopyFailed,
    ErrHotkeyInit,
    ErrHotkeyRegister,
    HotkeyFallback,
    ErrStartup,
    ToastCopied,
    ToastOcrDoneNoClipboard,
    ToastOcrFailed,
    ErrOcrNoLanguage,
    ErrOcrLangList,
    ErrOcrLangKeyword,
    ErrOcrNoText,
    ErrOcrCancelled,
    ErrOcrStart,
    ErrOcrStatus,
    ErrOcrResult,
    ErrOcrEngine,
    ErrOcrBitmap,
    ErrBufferCreate,
    ErrBufferLength,
    ErrBufferAccess,
    ErrBufferPointer,
    ErrClipboard,
    ErrSoftbufferInit,
    ErrSoftbufferSurface,
    ErrMonitorHwnd,
    ErrScreenSize,
    ErrScreenDc,
    ErrMemDc,
    ErrBitmapCreate,
    ErrBitBlt,
    ErrGetDibits,
    ErrCreateDir,
    ErrSaveAt,
    ErrCopyFailed,
    ErrWhiteboardSave,
    ErrRegistryOpen,
    ErrRegistryWrite,
    ErrRegistryDelete,
    ErrProgramMissing,
    ErrLaunchStart,
    ErrLauncherWrite,
    ErrLauncherDuplicate,
    LauncherGone,
    InvalidLauncherIndex,
}

pub fn t(key: Key) -> &'static str {
    let en = lang() == Lang::En;
    match key {
        Key::AppName => if en { "Toolbox" } else { "工具箱" },
        Key::TrayRegion => if en { "Region Capture (Ctrl+Alt+A)" } else { "区域截图 (Ctrl+Alt+A)" },
        Key::TrayFull => if en { "Full-screen Capture" } else { "全屏截图" },
        Key::TrayWhiteboard => if en { "Whiteboard" } else { "白板" },
        Key::TrayHardware => if en { "Hardware Monitor" } else { "硬件监控" },
        Key::TrayAutostart => if en { "Run at Startup" } else { "开机启动" },
        Key::TrayOpenDir => if en { "Open Screenshots Folder" } else { "打开截图目录" },
        Key::TrayQuit => if en { "Exit" } else { "退出" },
        Key::TrayLauncherEmpty => if en { "No launchers yet" } else { "暂无快捷程序" },
        Key::TrayLauncherAdd => if en { "Add Program..." } else { "添加程序..." },
        Key::TrayRemoveItem => if en { "Remove: {0}" } else { "移除: {0}" },
        Key::TrayRemoveMenu => if en { "Remove Programs" } else { "移除程序" },
        Key::TrayLaunchersMenu => if en { "Launchers" } else { "快捷入口" },
        Key::TrayTooltip => if en { "Toolbox · Screenshot" } else { "工具箱 · 截图" },
        Key::LangMenu => if en { "Language" } else { "语言" },
        Key::LangZhItem => "中文",
        Key::LangEnItem => "English",
        Key::TitleCapture => if en { "Toolbox Capture" } else { "工具箱截图" },
        Key::TitleMonitor => if en { "Hardware Monitor" } else { "硬件监控" },
        Key::SaveTitle => if en { "Save Image" } else { "保存截图" },
        Key::PickerTitle => if en { "Add Launcher Program" } else { "添加快捷入口程序" },
        Key::FilterPng => if en { "PNG image (*.png)" } else { "PNG 图片 (*.png)" },
        Key::FilterExe => if en { "Programs (*.exe)" } else { "程序 (*.exe)" },
        Key::FilterAll => if en { "All files (*.*)" } else { "所有文件 (*.*)" },
        Key::NameShot => if en { "screenshot" } else { "截图" },
        Key::NameOcr => if en { "ocr" } else { "识别" },
        Key::GlyphOcr => if en { "T" } else { "文" },
        Key::MetricDiskTemp => if en { "Disk Temp" } else { "硬盘温度" },
        Key::MetricCpuTemp => if en { "CPU Temp" } else { "CPU温度" },
        Key::MetricGpuTemp => if en { "GPU Temp" } else { "GPU温度" },
        Key::MetricMemUsage => if en { "Memory Usage" } else { "内存使用率" },
        Key::MetricGpuUsage => if en { "GPU Usage" } else { "GPU使用率" },
        Key::MetricCpuUsage => if en { "CPU Usage" } else { "CPU使用率" },
        Key::ErrRegionFailed => if en { "Region capture failed" } else { "区域截图失败" },
        Key::ErrFullFailed => if en { "Full-screen capture failed" } else { "全屏截图失败" },
        Key::ErrAutostartFailed => if en { "Failed to set autostart" } else { "设置开机启动失败" },
        Key::ErrAddLauncher => if en { "Failed to add launcher" } else { "添加快捷入口失败" },
        Key::ErrSaveLauncher => if en { "Failed to save launcher config" } else { "保存快捷入口失败" },
        Key::ErrOpenPicker => if en { "Failed to open file picker" } else { "打开文件选择框失败" },
        Key::ErrLaunchFailed => if en { "Failed to launch program" } else { "启动程序失败" },
        Key::ErrOpenWhiteboard => if en { "Failed to open whiteboard" } else { "打开白板失败" },
        Key::ErrOpenMonitor => if en { "Failed to open hardware monitor" } else { "打开硬件监控失败" },
        Key::ErrSaveFailed => if en { "Save failed" } else { "保存失败" },
        Key::ErrSaveBothFailed => if en { "Failed to save the screenshot, and the copy to clipboard also failed" } else { "截图保存失败，复制到剪贴板也失败" },
        Key::ErrSavedCopyFailed => if en { "Screenshot copied to clipboard, but saving failed" } else { "截图已复制到剪贴板，但保存失败" },
        Key::ErrHotkeyInit => if en { "Failed to initialize the global hotkey" } else { "初始化全局快捷键失败" },
        Key::ErrHotkeyRegister => if en { "Failed to register Ctrl+Alt+A (it may be taken by another program)" } else { "注册快捷键 Ctrl+Alt+A 失败（可能被其他程序占用）" },
        Key::HotkeyFallback => if en { "You can still click the tray icon to capture." } else { "仍可点击托盘图标截图。" },
        Key::ErrStartup => if en { "Toolbox failed to start" } else { "工具箱启动失败" },
        Key::ToastCopied => if en { "Copied to clipboard" } else { "已复制到剪贴板" },
        Key::ToastOcrDoneNoClipboard => if en { "OCR finished, but writing to the clipboard failed" } else { "识别完成，但写入剪贴板失败" },
        Key::ToastOcrFailed => if en { "OCR failed" } else { "识别失败" },
        Key::ErrOcrNoLanguage => if en { "No OCR language available. Install a language pack (with OCR support) in Windows Settings → Time & language → Language." } else { "没有可用的 OCR 语言，请在 Windows 设置 → 时间和语言 → 语言 安装语言包（含 OCR 组件）" },
        Key::ErrOcrLangList => if en { "The user language does not support OCR. Available languages: {0}" } else { "当前用户语言不支持 OCR，可用的识别语言：{0}" },
        Key::ErrOcrLangKeyword => if en { "language" } else { "语言" },
        Key::ErrOcrNoText => if en { "No text was recognized" } else { "未识别到文字" },
        Key::ErrOcrCancelled => if en { "Recognition cancelled" } else { "识别被取消" },
        Key::ErrOcrStart => if en { "Failed to start OCR" } else { "启动文字识别失败" },
        Key::ErrOcrStatus => if en { "Failed to query the OCR status" } else { "查询识别状态失败" },
        Key::ErrOcrResult => if en { "Failed to read OCR results" } else { "读取识别结果失败" },
        Key::ErrOcrEngine => if en { "Failed to create the OCR engine" } else { "创建识别引擎失败" },
        Key::ErrOcrBitmap => if en { "Failed to build the OCR bitmap" } else { "构建识别位图失败" },
        Key::ErrBufferCreate => if en { "Failed to create the buffer" } else { "创建缓冲区失败" },
        Key::ErrBufferLength => if en { "Failed to set the buffer length" } else { "设置缓冲区长度失败" },
        Key::ErrBufferAccess => if en { "Failed to get buffer byte access" } else { "获取缓冲区字节访问失败" },
        Key::ErrBufferPointer => if en { "Failed to get the buffer pointer" } else { "获取缓冲区指针失败" },
        Key::ErrClipboard => if en { "Cannot access the clipboard" } else { "无法访问剪贴板" },
        Key::ErrSoftbufferInit => if en { "Failed to initialize the soft buffer" } else { "初始化软缓冲失败" },
        Key::ErrSoftbufferSurface => if en { "Failed to create the drawing surface" } else { "创建软缓冲绘制表面失败" },
        Key::ErrMonitorHwnd => if en { "Failed to get the monitor window handle" } else { "无法获取硬件监控窗口句柄" },
        Key::ErrScreenSize => if en { "Cannot get the screen size" } else { "无法获取屏幕尺寸" },
        Key::ErrScreenDc => if en { "Failed to get the screen DC" } else { "获取屏幕 DC 失败" },
        Key::ErrMemDc => if en { "Failed to create a memory DC" } else { "创建内存 DC 失败" },
        Key::ErrBitmapCreate => if en { "Failed to create a bitmap" } else { "创建位图失败" },
        Key::ErrBitBlt => if en { "BitBlt failed to copy the screen" } else { "BitBlt 拷贝屏幕失败" },
        Key::ErrGetDibits => if en { "GetDIBits failed to read pixels ({0}/{1} rows)" } else { "GetDIBits 读取像素失败（{0}/{1} 行）" },
        Key::ErrCreateDir => if en { "Failed to create directory {0}" } else { "无法创建目录 {0}" },
        Key::ErrSaveAt => if en { "Save failed: {0}" } else { "保存失败 {0}" },
        Key::ErrCopyFailed => if en { "Failed to copy to clipboard" } else { "复制到剪贴板失败" },
        Key::ErrWhiteboardSave => if en { "Failed to save the whiteboard" } else { "白板保存失败" },
        Key::ErrRegistryOpen => if en { "Failed to open the registry startup key (error code {0})" } else { "无法打开注册表启动项（错误码 {0}）" },
        Key::ErrRegistryWrite => if en { "Failed to write the registry startup value (error code {0})" } else { "写入注册表启动项失败（错误码 {0}）" },
        Key::ErrRegistryDelete => if en { "Failed to delete the registry startup value (error code {0})" } else { "删除注册表启动项失败（错误码 {0}）" },
        Key::ErrProgramMissing => if en { "Program not found" } else { "程序不存在" },
        Key::ErrLaunchStart => if en { "Failed to start" } else { "启动失败" },
        Key::ErrLauncherWrite => if en { "Failed to write launcher config" } else { "写入快捷入口配置失败" },
        Key::ErrLauncherDuplicate => if en { "That program is already in the launchers" } else { "该程序已在快捷入口中" },
        Key::LauncherGone => if en { "That launcher no longer exists; reopen the menu." } else { "该快捷入口已不存在，请重新打开菜单。" },
        Key::InvalidLauncherIndex => if en { "Invalid launcher index." } else { "无效的快捷入口编号。" },
    }
}

/// 用 `{0}`、`{1}` 占位符填充带参数的文案。
pub fn fmt(key: Key, args: &[&dyn std::fmt::Display]) -> String {
    let template = t(key);
    let mut out = String::with_capacity(template.len() + args.len() * 16);
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '{' {
            let mut index = String::new();
            while let Some(&d) = chars.peek() {
                if d.is_ascii_digit() {
                    index.push(d);
                    chars.next();
                } else {
                    break;
                }
            }
            if chars.peek() == Some(&'}') && !index.is_empty() {
                chars.next();
                match index.parse::<usize>().ok().and_then(|i| args.get(i)) {
                    Some(arg) => out.push_str(&arg.to_string()),
                    None => out.push_str(&format!("{{{index}}}")),
                }
                continue;
            }
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_language_is_chinese() {
        assert_eq!(lang(), Lang::Zh);
        assert_eq!(t(Key::AppName), "工具箱");
    }

    #[test]
    fn placeholders_are_filled_by_position() {
        assert_eq!(fmt(Key::TrayRemoveItem, &[&"notepad"]), "移除: notepad");
        assert_eq!(fmt(Key::ErrCreateDir, &[&"/tmp/x"]), "无法创建目录 /tmp/x");
        assert_eq!(fmt(Key::ErrGetDibits, &[&7, &10]), "GetDIBits 读取像素失败（7/10 行）");
    }
}
