//! 硬件监控小浮窗：40% 不透明度的黑色圆角底、一行 3 项共 2 行，每秒刷新。
//!
//! 窗口使用 Win32 分层窗口（`UpdateLayeredWindow`）实现逐像素透明；
//! 默认鼠标穿透（不拦截下层窗口操作），按住 Ctrl 时可在浮窗任意位置拖动；
//! 文字通过 GDI 绘制到 32 位 DIB 后提取抗锯齿覆盖率再与半透明黑底合成。

use std::ffi::c_void;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Result, anyhow};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE,
    DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FW_NORMAL, FW_SEMIBOLD, GetDC, HDC, HFONT,
    HGDIOBJ, HBITMAP, OUT_DEFAULT_PRECIS, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, GWL_EXSTYLE, GWLP_WNDPROC, GetWindowLongPtrW, GetWindowRect,
    HTCAPTION, HTTRANSPARENT, MA_NOACTIVATE, PostMessageW, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, ULW_ALPHA,
    UpdateLayeredWindow, WM_APP, WM_MOUSEACTIVATE, WM_NCHITTEST, WNDPROC, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event_loop::ActiveEventLoop;
use winit::platform::windows::WindowAttributesExtWindows;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowId, WindowLevel};

use crate::canvas::Rect;
use crate::hardware::Snapshot;
use crate::i18n::{self, Key};

/// 浮窗逻辑尺寸（像素）。
pub const WIDTH: f64 = 360.0;
pub const HEIGHT: f64 = 72.0;
/// 背景不透明度：40% 黑色。
pub const BACKGROUND_ALPHA: f64 = 0.4;
const CORNER_RADIUS: f64 = 10.0;
const PAD_X: f64 = 10.0;
const PAD_Y: f64 = 10.0;
const COL_GAP: f64 = 6.0;
const ROW_GAP: f64 = 4.0;
const LABEL_FONT_PX: f64 = 12.0;
const VALUE_FONT_PX: f64 = 13.0;
const SCREEN_MARGIN: f64 = 16.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Metric {
    DiskTemp,
    CpuTemp,
    GpuTemp,
    MemUsage,
    GpuUsage,
    CpuUsage,
}

/// 按需求顺序排列：第一行 硬盘温度 / CPU温度 / GPU温度，第二行 内存使用率 / GPU使用率 / CPU使用率。
pub const METRICS: [Metric; 6] = [
    Metric::DiskTemp,
    Metric::CpuTemp,
    Metric::GpuTemp,
    Metric::MemUsage,
    Metric::GpuUsage,
    Metric::CpuUsage,
];

impl Metric {
    pub fn label(self) -> &'static str {
        match self {
            Metric::DiskTemp => i18n::t(Key::MetricDiskTemp),
            Metric::CpuTemp => i18n::t(Key::MetricCpuTemp),
            Metric::GpuTemp => i18n::t(Key::MetricGpuTemp),
            Metric::MemUsage => i18n::t(Key::MetricMemUsage),
            Metric::GpuUsage => i18n::t(Key::MetricGpuUsage),
            Metric::CpuUsage => i18n::t(Key::MetricCpuUsage),
        }
    }

    pub fn value(self, snapshot: &Snapshot) -> String {
        let (raw, unit, is_percent) = match self {
            Metric::DiskTemp => (snapshot.disk_temp, "°C", false),
            Metric::CpuTemp => (snapshot.cpu_temp, "°C", false),
            Metric::GpuTemp => (snapshot.gpu_temp, "°C", false),
            Metric::MemUsage => (snapshot.mem_usage, "%", true),
            Metric::GpuUsage => (snapshot.gpu_usage, "%", true),
            Metric::CpuUsage => (snapshot.cpu_usage, "%", true),
        };
        match raw {
            Some(value) if value.is_finite() => {
                let value = if is_percent {
                    value.clamp(0.0, 100.0)
                } else {
                    value.max(0.0)
                };
                format!("{}{unit}", value.round() as i64)
            }
            _ => "--".to_string(),
        }
    }
}

/// 6 个指标格子的位置，按 3 列 2 行排布。
pub fn cell_rects(width: u32, height: u32, scale: f64) -> [Rect; 6] {
    let width = width as f64;
    let height = height as f64;
    let pad_x = PAD_X * scale;
    let pad_y = PAD_Y * scale;
    let gap_x = COL_GAP * scale;
    let gap_y = ROW_GAP * scale;
    let cell_w = ((width - 2.0 * pad_x - 2.0 * gap_x) / 3.0).max(0.0);
    let cell_h = ((height - 2.0 * pad_y - gap_y) / 2.0).max(0.0);

    let mut rects = [Rect::new(0, 0, 0, 0); 6];
    for (index, rect) in rects.iter_mut().enumerate() {
        let col = (index % 3) as f64;
        let row = (index / 3) as f64;
        let x0 = pad_x + col * (cell_w + gap_x);
        let y0 = pad_y + row * (cell_h + gap_y);
        *rect = Rect::new(
            x0.round() as i64,
            y0.round() as i64,
            (x0 + cell_w).round() as i64,
            (y0 + cell_h).round() as i64,
        );
    }
    rects
}

/// 圆角矩形在像素 (x, y) 上的覆盖度（0~1）。
pub fn rounded_rect_coverage(x: f64, y: f64, width: f64, height: f64, radius: f64) -> f64 {
    let px = x + 0.5;
    let py = y + 0.5;
    let radius = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    let nearest_x = px.clamp(radius, width - radius);
    let nearest_y = py.clamp(radius, height - radius);
    let dx = px - nearest_x;
    let dy = py - nearest_y;
    // 位于圆角矩形内部核心区域时完全覆盖（半径可能为 0）
    if dx == 0.0 && dy == 0.0 {
        return 1.0;
    }
    let distance = (dx * dx + dy * dy).sqrt() - radius;
    (0.5 - distance).clamp(0.0, 1.0)
}

/// 把图层覆盖率（label/value 各 0~255）合成为预乘 Alpha 的 BGRA 位图。
pub fn compose_pixels(
    width: u32,
    height: u32,
    radius: f64,
    label_cov: &[u8],
    value_cov: &[u8],
) -> Vec<u8> {
    let total = width as usize * height as usize;
    let mut out = vec![0u8; total * 4];
    let base_alpha = BACKGROUND_ALPHA;

    for y in 0..height {
        for x in 0..width {
            let index = y as usize * width as usize + x as usize;
            let corner = rounded_rect_coverage(x as f64, y as f64, width as f64, height as f64, radius);
            if corner <= 0.0 {
                continue;
            }

            // 黑色背景（预乘 RGB 为 0）
            let mut alpha = base_alpha * corner;
            let mut rgb = 0.0;

            let label = label_cov.get(index).copied().unwrap_or(0) as f64 / 255.0 * corner;
            if label > 0.0 {
                rgb = 214.0 * label;
                alpha = label + alpha * (1.0 - label);
            }

            let value = value_cov.get(index).copied().unwrap_or(0) as f64 / 255.0 * corner;
            if value > 0.0 {
                rgb = 255.0 * value + rgb * (1.0 - value);
                alpha = value + alpha * (1.0 - value);
            }

            let channel = (rgb.round() as u32).min(255) as u8;
            let alpha = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            let offset = index * 4;
            out[offset] = channel;
            out[offset + 1] = channel;
            out[offset + 2] = channel;
            out[offset + 3] = alpha;
        }
    }
    out
}

/// 32 位自上而下 DIB 与内存 DC 的 RAII 包装。
struct GdiSurface {
    dc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    bits: *mut u8,
    width: i32,
    height: i32,
}

impl GdiSurface {
    fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            if dc.is_null() {
                return None;
            }

            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = width;
            info.bmiHeader.biHeight = -height; // 负数：自上而下
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB;

            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(
                dc,
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }

            let old_bitmap = SelectObject(dc, bitmap);
            let bits = bits as *mut u8;
            std::ptr::write_bytes(bits, 0, width as usize * height as usize * 4);

            Some(Self {
                dc,
                bitmap,
                old_bitmap,
                bits,
                width,
                height,
            })
        }
    }

    fn width(&self) -> i32 {
        self.width
    }

    fn height(&self) -> i32 {
        self.height
    }

    fn pixels_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.width as usize * self.height as usize * 4) }
    }
}

impl Drop for GdiSurface {
    fn drop(&mut self) {
        unsafe {
            if !self.old_bitmap.is_null() {
                SelectObject(self.dc, self.old_bitmap);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
        }
    }
}

fn create_font(pixel_height: f64, weight: i32) -> HFONT {
    let face: Vec<u16> = "Microsoft YaHei".encode_utf16().chain(std::iter::once(0)).collect();
    let height = -(pixel_height.round().max(1.0) as i32);
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            ANTIALIASED_QUALITY as u32,
            DEFAULT_PITCH as u32,
            face.as_ptr(),
        )
    }
}

fn draw_cell_text(dc: HDC, text: &str, rect: Rect, format: u32) {
    let wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return;
    }
    let mut bounds = RECT {
        left: rect.x0 as i32,
        top: rect.y0 as i32,
        right: rect.x1 as i32,
        bottom: rect.y1 as i32,
    };
    unsafe {
        DrawTextW(
            dc,
            wide.as_ptr(),
            wide.len() as i32,
            &mut bounds,
            format | DT_SINGLE_LINE_FLAGS,
        );
    }
}

const DT_SINGLE_LINE_FLAGS: u32 = DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX;

/// 将标签（红色通道）与数值（绿色通道）绘制到 DIB，提取为两个覆盖率图层。
fn render_text_layers(surface: &mut GdiSurface, snapshot: &Snapshot) -> Option<(Vec<u8>, Vec<u8>)> {
    let width = surface.width() as u32;
    let height = surface.height() as u32;
    let scale = width as f64 / WIDTH;
    let rects = cell_rects(width, height, scale);

    unsafe {
        let label_font = create_font(LABEL_FONT_PX * scale, FW_NORMAL as i32);
        let value_font = create_font(VALUE_FONT_PX * scale, FW_SEMIBOLD as i32);
        if label_font.is_null() || value_font.is_null() {
            if !label_font.is_null() {
                DeleteObject(label_font);
            }
            if !value_font.is_null() {
                DeleteObject(value_font);
            }
            return None;
        }

        SetBkMode(surface.dc, TRANSPARENT as i32);

        // 标签用红色通道（R = 覆盖率）
        SelectObject(surface.dc, label_font);
        SetTextColor(surface.dc, 0x0000_00FF);
        for (index, metric) in METRICS.iter().enumerate() {
            draw_cell_text(surface.dc, metric.label(), rects[index], DT_LEFT);
        }

        // 数值用绿色通道（G = 覆盖率）
        SelectObject(surface.dc, value_font);
        SetTextColor(surface.dc, 0x0000_FF00);
        for (index, metric) in METRICS.iter().enumerate() {
            let value = metric.value(snapshot);
            draw_cell_text(surface.dc, &value, rects[index], DT_RIGHT);
        }

        SelectObject(surface.dc, label_font);
        DeleteObject(label_font);
        DeleteObject(value_font);
    }

    let pixels = surface.pixels_mut();
    let total = width as usize * height as usize;
    let mut label = Vec::with_capacity(total);
    let mut value = Vec::with_capacity(total);
    for px in pixels.chunks_exact(4) {
        label.push(px[2]);
        value.push(px[1]);
    }
    Some((label, value))
}

fn hwnd_of(window: &Window) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get() as HWND),
        _ => None,
    }
}

fn apply_layered_style(hwnd: HWND) {
    unsafe {
        let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let required = (WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as isize;
        let mut style = current | required;
        // 默认穿透；按住 Ctrl（交互模式）时移除穿透以便拖动窗口
        if INTERACTIVE.load(Ordering::Relaxed) {
            style &= !(WS_EX_TRANSPARENT as isize);
        } else {
            style |= WS_EX_TRANSPARENT as isize;
        }
        if style == current {
            return;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// 是否处于交互模式（按住 Ctrl，可拖动浮窗）。
static INTERACTIVE: AtomicBool = AtomicBool::new(false);
const WM_MONITOR_INTERACTIVE: u32 = WM_APP + 1;

/// winit 原始窗口过程的地址，用于把未处理的窗口消息转发回去。
static ORIGINAL_WNDPROC: AtomicIsize = AtomicIsize::new(0);

/// 子类化窗口过程：
/// - 默认穿透（配合 `WS_EX_TRANSPARENT`），鼠标事件交给下层窗口；
/// - 按住 Ctrl 进入交互模式后返回 `HTCAPTION`，按住左键即可拖动浮窗。
unsafe extern "system" fn monitor_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MONITOR_INTERACTIVE => {
            INTERACTIVE.store(wparam != 0, Ordering::Relaxed);
            apply_layered_style(hwnd);
            return 0;
        }
        WM_NCHITTEST => {
            let ctrl_down = INTERACTIVE.load(Ordering::Relaxed)
                && (unsafe { GetAsyncKeyState(VK_CONTROL as i32) } as u16 & 0x8000) != 0;
            return if ctrl_down {
                HTCAPTION as LRESULT
            } else {
                HTTRANSPARENT as LRESULT
            };
        }
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        _ => {}
    }

    let original = ORIGINAL_WNDPROC.load(Ordering::Relaxed);
    if original != 0 {
        let original: WNDPROC = unsafe { std::mem::transmute(original) };
        unsafe { CallWindowProcW(original, hwnd, msg, wparam, lparam) }
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}

fn install_monitor_proc(hwnd: HWND) {
    unsafe {
        let previous =
            SetWindowLongPtrW(hwnd, GWLP_WNDPROC, monitor_wndproc as *const () as usize as isize);
        if previous != 0 {
            ORIGINAL_WNDPROC.store(previous, Ordering::Relaxed);
        }
    }
}

/// 监听全局 Ctrl 键状态，切换浮窗的穿透/可拖动模式。
fn start_modifier_watch(hwnd: HWND, stop: Arc<AtomicBool>) -> JoinHandle<()> {
    let hwnd_value = hwnd as usize;
    thread::spawn(move || {
        let mut last = false;
        while !stop.load(Ordering::Relaxed) {
            let ctrl = (unsafe { GetAsyncKeyState(VK_CONTROL as i32) } as u16 & 0x8000) != 0;
            if ctrl != last {
                last = ctrl;
                unsafe {
                    PostMessageW(
                        hwnd_value as HWND,
                        WM_MONITOR_INTERACTIVE,
                        usize::from(ctrl),
                        0,
                    );
                }
            }
            thread::sleep(Duration::from_millis(30));
        }
    })
}

fn present_layered(hwnd: HWND, surface: &GdiSurface) {
    // winit 在显示/移动窗口后可能重写扩展样式，每次呈现前确保分层样式仍在
    apply_layered_style(hwnd);
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        if screen.is_null() {
            return;
        }
        let size = SIZE {
            cx: surface.width(),
            cy: surface.height(),
        };
        let source = POINT { x: 0, y: 0 };
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let mut destination = POINT { x: 0, y: 0 };
        if GetWindowRect(hwnd, &mut rect) != 0 {
            destination = POINT {
                x: rect.left,
                y: rect.top,
            };
        }
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        UpdateLayeredWindow(
            hwnd,
            screen,
            &destination,
            &size,
            surface.dc,
            &source,
            0,
            &blend,
            ULW_ALPHA,
        );
        ReleaseDC(std::ptr::null_mut(), screen);
    }
}

pub struct Monitor {
    window_id: WindowId,
    window: Rc<Window>,
    hwnd: HWND,
    snapshot: Snapshot,
    modifier_stop: Arc<AtomicBool>,
    modifier_thread: Option<JoinHandle<()>>,
}

impl Monitor {
    pub fn open(event_loop: &ActiveEventLoop) -> Result<Self> {
        let attributes = Window::default_attributes()
            .with_title(i18n::t(Key::TitleMonitor))
            .with_decorations(false)
            .with_resizable(false)
            .with_visible(false)
            .with_active(false)
            .with_skip_taskbar(true)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_inner_size(LogicalSize::new(WIDTH, HEIGHT));

        let window = Rc::new(event_loop.create_window(attributes)?);
        let hwnd = hwnd_of(&window)
            .ok_or_else(|| anyhow!("{}", i18n::t(Key::ErrMonitorHwnd)))?;
        install_monitor_proc(hwnd);

        // 默认停在主显示器右上角
        let size = window.inner_size();
        let scale = window.scale_factor();
        if let Some(monitor) = event_loop.primary_monitor() {
            let position = monitor.position();
            let monitor_size = monitor.size();
            let margin = (SCREEN_MARGIN * scale).round() as i32;
            let x = position.x + monitor_size.width as i32 - size.width as i32 - margin;
            let y = position.y + margin;
            window.set_outer_position(PhysicalPosition::new(x, y));
        }

        let modifier_stop = Arc::new(AtomicBool::new(false));
        let modifier_thread = Some(start_modifier_watch(hwnd, modifier_stop.clone()));
        let mut monitor = Self {
            window_id: window.id(),
            window,
            hwnd,
            snapshot: Snapshot::default(),
            modifier_stop,
            modifier_thread,
        };
        // 先显示再由 present_layered 应用分层样式并绘制首帧，避免 winit 覆盖扩展样式
        monitor.window.set_visible(true);
        monitor.repaint();
        Ok(monitor)
    }

    pub fn id(&self) -> WindowId {
        self.window_id
    }

    pub fn update(&mut self, snapshot: Snapshot) {
        self.snapshot = snapshot;
        self.repaint();
    }

    pub fn repaint(&mut self) {
        let size = self.window.inner_size();
        let (width, height) = (size.width, size.height);
        if width == 0 || height == 0 {
            return;
        }
        let scale = (width as f64 / WIDTH).max(0.5);

        let Some(mut surface) = GdiSurface::new(width as i32, height as i32) else {
            return;
        };
        let Some((label, value)) = render_text_layers(&mut surface, &self.snapshot) else {
            return;
        };
        let pixels = compose_pixels(width, height, CORNER_RADIUS * scale, &label, &value);
        surface.pixels_mut().copy_from_slice(&pixels);
        present_layered(self.hwnd, &surface);
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.modifier_stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.modifier_thread.take() {
            let _ = thread.join();
        }
        INTERACTIVE.store(false, Ordering::Relaxed);
        let original = ORIGINAL_WNDPROC.swap(0, Ordering::Relaxed);
        if original != 0 {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_WNDPROC, original);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics_are_three_per_row_in_requested_order() {
        assert_eq!(METRICS.len(), 6);
        let labels: Vec<&str> = METRICS.iter().map(|metric| metric.label()).collect();
        assert_eq!(
            labels,
            [
                "硬盘温度",
                "CPU温度",
                "GPU温度",
                "内存使用率",
                "GPU使用率",
                "CPU使用率"
            ]
        );

        let rects = cell_rects(360, 72, 1.0);
        // 第一行 3 个，第二行 3 个
        assert_eq!(rects[0].y0, rects[1].y0);
        assert_eq!(rects[1].y0, rects[2].y0);
        assert!(rects[3].y0 > rects[0].y0);
        assert_eq!(rects[3].y0, rects[4].y0);
        assert_eq!(rects[4].y0, rects[5].y0);
        // 同一行从左到右排列且不重叠
        for pair in rects.windows(2) {
            if pair[0].y0 == pair[1].y0 {
                assert!(pair[0].x1 <= pair[1].x0);
            }
        }
        for rect in &rects {
            assert!(rect.x0 >= 0 && rect.y0 >= 0);
            assert!(rect.x1 <= 360 && rect.y1 <= 72);
        }
    }

    #[test]
    fn metric_values_format_temperature_and_usage() {
        let snapshot = Snapshot {
            disk_temp: Some(46.4),
            cpu_temp: Some(55.6),
            gpu_temp: None,
            mem_usage: Some(63.2),
            gpu_usage: Some(120.0),
            cpu_usage: Some(12.5),
        };
        assert_eq!(Metric::DiskTemp.value(&snapshot), "46°C");
        assert_eq!(Metric::CpuTemp.value(&snapshot), "56°C");
        assert_eq!(Metric::GpuTemp.value(&snapshot), "--");
        assert_eq!(Metric::MemUsage.value(&snapshot), "63%");
        assert_eq!(Metric::GpuUsage.value(&snapshot), "100%");
        assert_eq!(Metric::CpuUsage.value(&snapshot), "13%");
    }

    #[test]
    fn compose_uses_forty_percent_black_and_rounded_corners() {
        let (width, height) = (40u32, 40u32);
        let label = vec![0u8; (width * height) as usize];
        let value = vec![0u8; (width * height) as usize];
        let pixels = compose_pixels(width, height, 8.0, &label, &value);

        let center = ((20 * width + 20) * 4) as usize;
        assert_eq!(&pixels[center..center + 4], &[0, 0, 0, 102]);
        // 圆角外侧完全透明
        assert_eq!(&pixels[0..4], &[0, 0, 0, 0]);
    }

    #[test]
    fn compose_draws_opaque_text_over_background() {
        let (width, height) = (10u32, 10u32);
        let mut label = vec![0u8; 100];
        let mut value = vec![0u8; 100];
        label[5 * 10 + 2] = 255;
        value[5 * 10 + 6] = 255;
        let pixels = compose_pixels(width, height, 0.0, &label, &value);

        let label_px = ((5 * 10 + 2) * 4) as usize;
        assert_eq!(pixels[label_px + 3], 255);
        assert_eq!(pixels[label_px], 214);

        let value_px = ((5 * 10 + 6) * 4) as usize;
        assert_eq!(pixels[value_px + 3], 255);
        assert_eq!(pixels[value_px], 255);
    }

    #[test]
    fn rounded_rect_coverage_is_one_in_center_and_zero_far_corner() {
        assert_eq!(rounded_rect_coverage(20.0, 20.0, 40.0, 40.0, 8.0), 1.0);
        assert_eq!(rounded_rect_coverage(0.0, 0.0, 40.0, 40.0, 8.0), 0.0);
        assert_eq!(rounded_rect_coverage(10.0, 0.0, 40.0, 40.0, 8.0), 1.0);
    }
}
