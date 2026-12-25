use std::borrow::Cow;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use crate::i18n::{self, Key};
use image::RgbaImage;
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC,
    SRCCOPY, SelectObject,
};
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, MB_ICONERROR, MB_ICONWARNING, MB_OK, MESSAGEBOX_STYLE,
    MessageBoxW,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

pub struct Capture {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Capture {
    pub fn to_image(&self) -> RgbaImage {
        RgbaImage::from_raw(self.width, self.height, self.rgba.clone()).expect("截图数据尺寸不匹配")
    }
}

/// 必须在创建任何窗口之前调用，保证截到的是物理像素而不是被系统缩放后的模糊图。
pub fn init() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn capture_virtual_screen() -> Result<Capture> {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if width <= 0 || height <= 0 {
            bail!("{}", i18n::t(Key::ErrScreenSize));
        }

        let screen_dc = GetDC(std::ptr::null_mut());
        if screen_dc.is_null() {
            bail!("{}", i18n::t(Key::ErrScreenDc));
        }

        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            bail!("{}", i18n::t(Key::ErrMemDc));
        }

        let bitmap = CreateCompatibleBitmap(screen_dc, width, height);
        if bitmap.is_null() {
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            bail!("{}", i18n::t(Key::ErrBitmapCreate));
        }

        let old = SelectObject(mem_dc, bitmap);
        let blt = BitBlt(
            mem_dc,
            0,
            0,
            width,
            height,
            screen_dc,
            x,
            y,
            SRCCOPY | CAPTUREBLT,
        );
        SelectObject(mem_dc, old);

        if blt == 0 {
            DeleteObject(bitmap);
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            bail!("{}", i18n::t(Key::ErrBitBlt));
        }

        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = width;
        bmi.bmiHeader.biHeight = -height; // 负数表示自上而下的行序
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        let mut rgba = vec![0u8; width as usize * height as usize * 4];
        let lines = GetDIBits(
            mem_dc,
            bitmap,
            0,
            height as u32,
            rgba.as_mut_ptr() as *mut _,
            &mut bmi,
            DIB_RGB_COLORS,
        );

        DeleteObject(bitmap);
        DeleteDC(mem_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);

        if lines != height {
            bail!("{}", i18n::fmt(Key::ErrGetDibits, &[&lines, &height]));
        }

        // GDI 给的是 BGRA，转换为 RGBA 并补满不透明度
        for px in rgba.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
            px[3] = 255;
        }

        Ok(Capture {
            x,
            y,
            width: width as u32,
            height: height as u32,
            rgba,
        })
    }
}

pub fn shots_dir() -> PathBuf {
    dirs::picture_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Toolbox")
}

pub fn default_file_name() -> String {
    default_file_name_named(i18n::t(Key::NameShot))
}

pub fn default_file_name_named(prefix: &str) -> String {
    format!(
        "{prefix}_{}.png",
        chrono::Local::now().format("%Y%m%d_%H%M%S_%3f")
    )
}

pub fn save_png(image: &RgbaImage) -> Result<PathBuf> {
    save_png_named(image, &default_file_name())
}

pub fn save_png_prefixed(image: &RgbaImage, prefix: &str) -> Result<PathBuf> {
    save_png_named(image, &default_file_name_named(prefix))
}

fn save_png_named(image: &RgbaImage, file_name: &str) -> Result<PathBuf> {
    let dir = shots_dir();
    std::fs::create_dir_all(&dir)
        .with_context(|| i18n::fmt(Key::ErrCreateDir, &[&dir.display()]))?;
    let path = dir.join(file_name);
    image
        .save(&path)
        .with_context(|| i18n::fmt(Key::ErrSaveAt, &[&path.display()]))?;
    Ok(path)
}

/// 弹出“另存为”对话框保存 PNG；用户取消时返回 Ok(None)。
pub fn save_png_as(image: &RgbaImage, owner: *mut std::ffi::c_void) -> Result<Option<PathBuf>> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetSaveFileNameW, OFN_EXPLORER, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    let dir = shots_dir();
    let _ = std::fs::create_dir_all(&dir);

    let suggested = dir.join(default_file_name());
    let mut file_buffer = vec![0u16; 2048];
    let suggested_wide: Vec<u16> = suggested.as_os_str().encode_wide().collect();
    let length = suggested_wide.len().min(file_buffer.len() - 1);
    file_buffer[..length].copy_from_slice(&suggested_wide[..length]);

    let filter: Vec<u16> = format!("{}\0*.png\0\0", i18n::t(Key::FilterPng))
        .encode_utf16()
        .collect();
    let title: Vec<u16> = format!("{}\0", i18n::t(Key::SaveTitle)).encode_utf16().collect();
    let extension: Vec<u16> = "png\0".encode_utf16().collect();
    let initial_dir: Vec<u16> = dir
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: file_buffer.as_mut_ptr(),
        nMaxFile: file_buffer.len() as u32,
        lpstrInitialDir: initial_dir.as_ptr(),
        lpstrTitle: title.as_ptr(),
        lpstrDefExt: extension.as_ptr(),
        Flags: OFN_OVERWRITEPROMPT
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_HIDEREADONLY
            | OFN_EXPLORER,
        ..Default::default()
    };

    if unsafe { GetSaveFileNameW(&mut dialog) } == 0 {
        return Ok(None);
    }

    let end = file_buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(file_buffer.len());
    let path = PathBuf::from(std::ffi::OsString::from_wide(&file_buffer[..end]));
    image
        .save(&path)
        .with_context(|| i18n::fmt(Key::ErrSaveAt, &[&path.display()]))?;
    Ok(Some(path))
}

pub fn copy_image(image: &RgbaImage) -> Result<()> {
    // 剪贴板可能被其他程序短暂占用，重试几次
    let mut last_error = None;
    for attempt in 0..4 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        match try_copy_image(image) {
            Ok(()) => return Ok(()),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.expect("至少尝试过一次"))
}

pub fn copy_text(text: &str) -> Result<()> {
    // 与 copy_image 相同：剪贴板可能被其他程序短暂占用，重试几次
    let mut last_error = None;
    for attempt in 0..4 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        match try_copy_text(text) {
            Ok(()) => return Ok(()),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.expect("至少尝试过一次"))
}

fn try_copy_text(text: &str) -> Result<()> {
    let mut clipboard = arboard::Clipboard::new().context(i18n::t(Key::ErrClipboard))?;
    clipboard.set_text(text)?;
    Ok(())
}

fn try_copy_image(image: &RgbaImage) -> Result<()> {
    let mut clipboard = arboard::Clipboard::new().context(i18n::t(Key::ErrClipboard))?;
    clipboard.set_image(arboard::ImageData {
        width: image.width() as usize,
        height: image.height() as usize,
        bytes: Cow::Owned(image.as_raw().clone()),
    })?;
    Ok(())
}

pub fn beep(success: bool) {
    unsafe {
        MessageBeep(if success { MB_OK } else { MB_ICONERROR });
    }
}

/// 发布版没有控制台，用系统对话框把错误告诉用户。
pub fn show_error(message: &str) {
    message_box(message, MB_ICONERROR | MB_OK);
}

pub fn show_warning(message: &str) {
    message_box(message, MB_ICONWARNING | MB_OK);
}

fn message_box(message: &str, style: MESSAGEBOX_STYLE) {
    let text: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
    let caption: Vec<u16> = i18n::t(Key::AppName)
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), style);
    }
}
