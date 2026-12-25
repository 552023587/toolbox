//! 文字栅格化：用 GDI 把文字绘制到 32 位内存 DIB，提取抗锯齿覆盖率掩码，
//! 再交给 `Canvas` 按标注颜色混色。掩码按 `(文字, 像素字号)` 缓存，避免每次重绘都调用 GDI。

use std::collections::HashMap;

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH,
    DIB_RGB_COLORS, DT_CALCRECT, DT_LEFT, DT_NOPREFIX, DT_NOCLIP, DT_TOP, DeleteDC, DeleteObject,
    DrawTextW, FW_NORMAL, HFONT, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT,
};

use crate::canvas::{Canvas, Point};

/// 字号档位（图像像素高度），A- / A+ 在这些档位间切换。
pub const FONT_SIZES: [i32; 6] = [16, 20, 24, 32, 40, 56];
pub const DEFAULT_FONT_SIZE: i32 = 24;

/// 掩码四周留白，避免抗锯齿边缘被裁掉。
const PAD: i32 = 2;
const MAX_ENTRIES: usize = 256;
const DRAW_FLAGS: u32 = DT_LEFT | DT_TOP | DT_NOPREFIX | DT_NOCLIP;

/// 一段文字在某个像素字号下的覆盖率掩码（覆盖度 0~255）。
pub struct Mask {
    pub width: i32,
    pub height: i32,
    stride: i32,
    coverage: Vec<u8>,
}

impl Mask {
    /// 以 `origin` 为文字块左上角，把掩码按 `color` 混入画布。
    pub fn draw(&self, canvas: &mut Canvas, origin: Point, color: u32) {
        for (index, &coverage) in self.coverage.iter().enumerate() {
            if coverage == 0 {
                continue;
            }
            let x = origin.0 + PAD as f64 + (index % self.stride as usize) as f64;
            let y = origin.1 + PAD as f64 + (index / self.stride as usize) as f64;
            canvas.blend(x.round() as i64, y.round() as i64, color, coverage);
        }
    }
}

/// `(文字, 像素字号)` 到掩码的缓存，选区关闭时随 Selection 一起释放。
pub struct TextCache {
    entries: HashMap<(String, i32), Mask>,
}

impl TextCache {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    pub fn mask(&mut self, text: &str, pixel_height: i32) -> Option<&Mask> {
        let key = (text.to_string(), pixel_height.clamp(1, 200));
        if !self.entries.contains_key(&key) {
            // 缓存上限，防止超长文本或反复改字号时内存无限增长
            if self.entries.len() >= MAX_ENTRIES {
                self.entries.clear();
            }
            let mask = render_mask(&key.0, key.1)?;
            self.entries.insert(key.clone(), mask);
        }
        self.entries.get(&key)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// 在字号档位之间前进一步（grow 为真时增大）。
pub fn step_font_size(current: i32, grow: bool) -> i32 {
    let index = FONT_SIZES
        .iter()
        .position(|&size| size >= current)
        .unwrap_or(FONT_SIZES.len() - 1);
    let next = if grow {
        (index + 1).min(FONT_SIZES.len() - 1)
    } else {
        index.saturating_sub(1)
    };
    FONT_SIZES[next]
}

fn create_font(pixel_height: i32) -> HFONT {
    let face: Vec<u16> = "Microsoft YaHei".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        CreateFontW(
            -pixel_height,
            0,
            0,
            0,
            FW_NORMAL as i32,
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

fn render_mask(text: &str, pixel_height: i32) -> Option<Mask> {
    let wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return None;
    }

    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        let font = create_font(pixel_height);
        if font.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old_font = SelectObject(dc, font);

        // 先用 DT_CALCRECT 测量文字块尺寸，再按实际尺寸建 DIB
        let mut bounds = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        DrawTextW(dc, wide.as_ptr(), wide.len() as i32, &mut bounds, DRAW_FLAGS | DT_CALCRECT);
        let text_width = bounds.right.max(1);
        let text_height = bounds.bottom.max(1);

        let stride = text_width + PAD * 2;
        let height = text_height + PAD * 2;

        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = stride;
        info.bmiHeader.biHeight = -height; // 负数：自上而下
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;

        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            SelectObject(dc, old_font);
            DeleteObject(font);
            DeleteDC(dc);
            return None;
        }
        let old_bitmap = SelectObject(dc, bitmap);

        let total = (stride * height) as usize;
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, total * 4);
        pixels.fill(0);

        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0x00FFFFFF);
        let mut rect = RECT {
            left: PAD,
            top: PAD,
            right: PAD + text_width,
            bottom: PAD + text_height,
        };
        DrawTextW(dc, wide.as_ptr(), wide.len() as i32, &mut rect, DRAW_FLAGS);

        let mut coverage = vec![0u8; total];
        for (index, px) in pixels.chunks_exact(4).enumerate() {
            coverage[index] = px[0].max(px[1]).max(px[2]);
        }

        SelectObject(dc, old_bitmap);
        SelectObject(dc, old_font);
        DeleteObject(bitmap);
        DeleteObject(font);
        DeleteDC(dc);

        Some(Mask {
            width: text_width,
            height: text_height,
            stride,
            coverage,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_reuses_masks_for_same_text_and_size() {
        let mut cache = TextCache::new();
        let info = cache
            .mask("标注", 24)
            .map(|mask| (mask.width, mask.height, mask.coverage.iter().any(|&c| c > 0)));
        let (width, height, painted) = info.expect("GDI 应当能栅格化文字");
        assert!(width > 0 && height > 0);
        assert!(painted, "文字掩码应当有非零覆盖率");

        assert_eq!(cache.len(), 1);
        assert!(cache.mask("标注", 24).is_some());
        assert_eq!(cache.len(), 1, "同一文字与字号应当复用缓存");
    }

    #[test]
    fn different_font_size_is_a_different_entry() {
        let mut cache = TextCache::new();
        let small = cache.mask("A", 24).map(|mask| (mask.width, mask.height));
        let large = cache.mask("A", 40).map(|mask| (mask.width, mask.height));
        let small = small.expect("应当能渲染");
        let large = large.expect("应当能渲染");
        assert_eq!(cache.len(), 2);
        assert!(large.0 > small.0 && large.1 > small.1);
    }

    #[test]
    fn empty_text_has_no_mask() {
        let mut cache = TextCache::new();
        assert!(cache.mask("", 24).is_none());
    }

    #[test]
    fn font_size_steps_between_presets_and_clamps_at_ends() {
        assert_eq!(step_font_size(24, true), 32);
        assert_eq!(step_font_size(24, false), 20);
        assert_eq!(step_font_size(FONT_SIZES[0], false), FONT_SIZES[0]);
        assert_eq!(step_font_size(FONT_SIZES[FONT_SIZES.len() - 1], true), FONT_SIZES[FONT_SIZES.len() - 1]);
    }
}
