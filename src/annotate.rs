use std::collections::HashSet;

use crate::canvas::{Canvas, Point, Rect};
use crate::text::{self, TextCache};

/// 可选标注颜色（0RGB），顺序与工具栏颜色按钮一致。
pub const COLORS: [u32; 6] = [0x00E5484D, 0x00F5C400, 0x0016A34A, 0x003B82F6, 0x00FFFFFF, 0x001F2329];
pub const ANNOTATION_COLOR: u32 = COLORS[0];
const MOSAIC_BLOCK_MIN: f64 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Rect,
    Ellipse,
    Arrow,
    Pen,
    Mosaic,
    Text,
}

#[derive(Clone, Debug)]
pub struct Annotation {
    pub tool: Tool,
    pub points: Vec<Point>,
    pub thickness: f64,
    pub brush: f64,
    pub block: f64,
    pub color: u32,
    /// 文字内容（仅 `Tool::Text`），支持 `\n` 换行。
    pub text: String,
    /// 字号，单位是图像像素高度（仅 `Tool::Text`）。
    pub font_size: i32,
}

impl Annotation {
    pub fn new(tool: Tool, start: Point, ui_scale: f64) -> Self {
        Self {
            tool,
            points: vec![start],
            thickness: 3.0 * ui_scale,
            brush: 18.0 * ui_scale,
            block: 10.0 * ui_scale,
            color: ANNOTATION_COLOR,
            text: String::new(),
            font_size: text::DEFAULT_FONT_SIZE,
        }
    }

    /// 文字块的图像坐标包围盒（左上角为 `points[0]`），用于命中测试和选中高亮。
    pub fn text_rect(&self, cache: &mut TextCache) -> Option<Rect> {
        let mask = cache.mask(&self.text, self.font_size)?;
        let Some(origin) = self.points.first().copied() else {
            return None;
        };
        Some(Rect::from_points(
            origin,
            (origin.0 + mask.width as f64, origin.1 + mask.height as f64),
        ))
    }

    /// 矩形/椭圆/箭头拖拽时更新终点。
    pub fn update_end(&mut self, point: Point) {
        if self.points.len() < 2 {
            self.points.push(point);
        } else {
            self.points[1] = point;
        }
    }

    /// 画笔/马赛克沿轨迹追加点，过近的点忽略以控制数量。
    pub fn push_point(&mut self, point: Point, min_distance: f64) {
        let Some(last) = self.points.last().copied() else {
            self.points.push(point);
            return;
        };
        let dx = point.0 - last.0;
        let dy = point.1 - last.1;
        if (dx * dx + dy * dy).sqrt() >= min_distance {
            self.points.push(point);
        }
    }

    pub fn is_meaningful(&self) -> bool {
        match self.tool {
            Tool::Pen => !self.points.is_empty(),
            Tool::Mosaic => !self.points.is_empty(),
            Tool::Text => !self.text.is_empty(),
            _ => {
                let Some((a, b)) = two_points(self) else {
                    return false;
                };
                (a.0 - b.0).abs() >= 2.0 || (a.1 - b.1).abs() >= 2.0
            }
        }
    }
}

/// 把图像坐标映射到目标缓冲区（窗口像素或导出的截图）坐标。
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub scale_x: f64,
    pub scale_y: f64,
    pub offset_x: f64,
    pub offset_y: f64,
}

impl View {
    pub fn new(scale_x: f64, scale_y: f64, offset_x: f64, offset_y: f64) -> Self {
        Self {
            scale_x,
            scale_y,
            offset_x,
            offset_y,
        }
    }

    #[cfg(test)]
    pub fn identity() -> Self {
        Self::new(1.0, 1.0, 0.0, 0.0)
    }

    pub fn point(&self, point: Point) -> Point {
        (
            point.0 * self.scale_x + self.offset_x,
            point.1 * self.scale_y + self.offset_y,
        )
    }

    pub fn scale(&self) -> f64 {
        (self.scale_x + self.scale_y) / 2.0
    }
}

pub fn draw_annotations(
    canvas: &mut Canvas,
    source: &[u32],
    source_width: u32,
    source_height: u32,
    annotations: &[Annotation],
    current: Option<&Annotation>,
    view: View,
    cache: &mut TextCache,
) {
    let mut mosaic_blocks = HashSet::new();
    for annotation in annotations {
        draw_one(
            canvas,
            source,
            source_width,
            source_height,
            annotation,
            view,
            &mut mosaic_blocks,
            cache,
        );
    }
    if let Some(annotation) = current {
        draw_one(
            canvas,
            source,
            source_width,
            source_height,
            annotation,
            view,
            &mut mosaic_blocks,
            cache,
        );
    }
}

fn draw_one(
    canvas: &mut Canvas,
    source: &[u32],
    source_width: u32,
    source_height: u32,
    annotation: &Annotation,
    view: View,
    mosaic_blocks: &mut HashSet<(i64, i64)>,
    cache: &mut TextCache,
) {
    let thickness = annotation.thickness * view.scale();
    let color = annotation.color;

    match annotation.tool {
        Tool::Rect => {
            if let Some((a, b)) = two_points(annotation) {
                let a = view.point(a);
                let b = view.point(b);
                canvas.line((a.0, a.1), (b.0, a.1), thickness, color);
                canvas.line((b.0, a.1), (b.0, b.1), thickness, color);
                canvas.line((b.0, b.1), (a.0, b.1), thickness, color);
                canvas.line((a.0, b.1), (a.0, a.1), thickness, color);
            }
        }
        Tool::Ellipse => {
            if let Some((a, b)) = two_points(annotation) {
                let rect = Rect::from_points(view.point(a), view.point(b));
                canvas.ellipse(rect, thickness, color);
            }
        }
        Tool::Arrow => {
            if let Some((a, b)) = two_points(annotation) {
                draw_arrow(canvas, view.point(a), view.point(b), thickness, color);
            }
        }
        Tool::Pen => {
            let points: Vec<Point> = annotation.points.iter().map(|p| view.point(*p)).collect();
            if points.len() == 1 {
                canvas.circle_filled(points[0], thickness / 2.0, color);
            }
            for pair in points.windows(2) {
                canvas.line(pair[0], pair[1], thickness, color);
            }
        }
        Tool::Mosaic => {
            draw_mosaic(
                canvas,
                source,
                source_width,
                source_height,
                annotation,
                view,
                mosaic_blocks,
            );
        }
        Tool::Text => {
            let Some(origin) = annotation.points.first().copied() else {
                return;
            };
            let pixel_size = (annotation.font_size as f64 * view.scale())
                .round()
                .max(1.0) as i32;
            let Some(mask) = cache.mask(&annotation.text, pixel_size) else {
                return;
            };
            mask.draw(canvas, view.point(origin), color);
        }
    }
}

fn two_points(annotation: &Annotation) -> Option<(Point, Point)> {
    match annotation.points.as_slice() {
        [a, b, ..] => Some((*a, *b)),
        _ => None,
    }
}

fn draw_arrow(canvas: &mut Canvas, a: Point, b: Point, thickness: f64, color: u32) {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let length = (dx * dx + dy * dy).sqrt();
    if length < 1.0 {
        return;
    }
    let angle = dy.atan2(dx);
    // 短箭头时头部跟着缩短，避免头部比箭身还长（clamp 的 min 大于 max 会 panic）
    let head = (thickness * 4.0).min(length * 0.6);

    canvas.line(a, b, thickness, color);
    for side in [-1.0, 1.0] {
        let wing_angle = angle + side * 2.55;
        let wing = (b.0 + wing_angle.cos() * head, b.1 + wing_angle.sin() * head);
        canvas.line(b, wing, thickness, color);
    }
}

fn draw_mosaic(
    canvas: &mut Canvas,
    source: &[u32],
    source_width: u32,
    source_height: u32,
    annotation: &Annotation,
    view: View,
    seen: &mut HashSet<(i64, i64)>,
) {
    let block = annotation.block.max(MOSAIC_BLOCK_MIN);
    let radius = annotation.brush.max(block);

    for stamp in &annotation.points {
        let min_block_x = ((stamp.0 - radius) / block).floor() as i64;
        let max_block_x = ((stamp.0 + radius) / block).floor() as i64;
        let min_block_y = ((stamp.1 - radius) / block).floor() as i64;
        let max_block_y = ((stamp.1 + radius) / block).floor() as i64;

        for block_y in min_block_y..=max_block_y {
            for block_x in min_block_x..=max_block_x {
                let center = (
                    (block_x as f64 + 0.5) * block,
                    (block_y as f64 + 0.5) * block,
                );
                let dx = center.0 - stamp.0;
                let dy = center.1 - stamp.1;
                if (dx * dx + dy * dy).sqrt() > radius + block * 0.5 {
                    continue;
                }
                if !seen.insert((block_x, block_y)) {
                    continue;
                }

                let image_x = (block_x as f64 * block).round() as i64;
                let image_y = (block_y as f64 * block).round() as i64;
                let image_size = block.round() as i64;
                let color = sample_block(
                    source,
                    source_width,
                    source_height,
                    image_x,
                    image_y,
                    image_size,
                );
                if color == 0 {
                    continue;
                }

                let top_left = view.point((image_x as f64, image_y as f64));
                let bottom_right =
                    view.point(((image_x + image_size) as f64, (image_y + image_size) as f64));
                let target = Rect::from_points(top_left, bottom_right);
                canvas.fill_rect(target, color);
            }
        }
    }
}

fn sample_block(
    source: &[u32],
    source_width: u32,
    source_height: u32,
    x: i64,
    y: i64,
    size: i64,
) -> u32 {
    let x0 = x.clamp(0, source_width as i64);
    let y0 = y.clamp(0, source_height as i64);
    let x1 = (x + size).clamp(x0, source_width as i64);
    let y1 = (y + size).clamp(y0, source_height as i64);
    if x1 <= x0 || y1 <= y0 {
        return 0;
    }

    let mut sums = [0u64; 3];
    for py in y0..y1 {
        let row = py as usize * source_width as usize;
        for px in x0..x1 {
            let color = source[row + px as usize];
            sums[0] += ((color >> 16) & 0xff) as u64;
            sums[1] += ((color >> 8) & 0xff) as u64;
            sums[2] += (color & 0xff) as u64;
        }
    }
    let count = ((x1 - x0) * (y1 - y0)) as u64;
    let r = (sums[0] / count) as u32;
    let g = (sums[1] / count) as u32;
    let b = (sums[2] / count) as u32;
    (r << 16) | (g << 8) | b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(width: u32, height: u32) -> Vec<u32> {
        (0..height)
            .flat_map(|y| (0..width).map(move |x| (x << 16) | (y << 8) | 0x20))
            .collect()
    }

    #[test]
    fn rect_annotation_renders_on_target() {
        let (width, height) = (200u32, 160u32);
        let source = gradient(width, height);
        let mut pixels = source.clone();
        let mut annotation = Annotation::new(Tool::Rect, (20.0, 30.0), 1.0);
        annotation.update_end((120.0, 100.0));

        {
            let mut cache = TextCache::new();
            let mut canvas = Canvas::new(&mut pixels, width, height);
            draw_annotations(
                &mut canvas,
                &source,
                width,
                height,
                &[annotation],
                None,
                View::identity(),
                &mut cache,
            );
        }

        assert_eq!(pixels[30 * width as usize + 70], ANNOTATION_COLOR);
        assert_ne!(pixels[65 * width as usize + 70], ANNOTATION_COLOR);
        assert_eq!(pixels[100 * width as usize + 70], ANNOTATION_COLOR);
        assert_eq!(pixels[65 * width as usize + 20], ANNOTATION_COLOR);
    }

    #[test]
    fn annotation_uses_custom_color_for_stroke() {
        let (width, height) = (200u32, 160u32);
        let source = gradient(width, height);
        let mut pixels = source.clone();
        let blue = 0x003B82F6;
        let mut annotation = Annotation::new(Tool::Rect, (20.0, 30.0), 1.0);
        annotation.color = blue;
        annotation.update_end((120.0, 100.0));

        // 默认颜色仍是调色板第一个颜色
        let default = Annotation::new(Tool::Rect, (20.0, 30.0), 1.0);
        assert_eq!(default.color, ANNOTATION_COLOR);

        {
            let mut cache = TextCache::new();
            let mut canvas = Canvas::new(&mut pixels, width, height);
            draw_annotations(
                &mut canvas,
                &source,
                width,
                height,
                &[annotation],
                None,
                View::identity(),
                &mut cache,
            );
        }

        assert_eq!(pixels[30 * width as usize + 70], blue);
        assert_eq!(pixels[100 * width as usize + 70], blue);
        assert_eq!(pixels[65 * width as usize + 20], blue);
        assert_ne!(pixels[65 * width as usize + 70], blue);
    }

    #[test]
    fn mosaic_uses_block_average() {
        let (width, height) = (64u32, 64u32);
        let source = gradient(width, height);
        let mut pixels = source.clone();
        let annotation = Annotation::new(Tool::Mosaic, (32.0, 32.0), 1.0);

        {
            let mut cache = TextCache::new();
            let mut canvas = Canvas::new(&mut pixels, width, height);
            draw_annotations(
                &mut canvas,
                &source,
                width,
                height,
                &[annotation],
                None,
                View::identity(),
                &mut cache,
            );
        }

        // 马赛克会在点击位置附近写入块平均色，不会保留原始渐变
        assert_ne!(
            pixels[32 * width as usize + 32],
            source[32 * width as usize + 32]
        );
        assert_eq!(
            pixels[32 * width as usize + 32],
            pixels[32 * width as usize + 33]
        );
    }

    #[test]
    fn view_offsets_annotations_for_export() {
        let (width, height) = (100u32, 100u32);
        let source = vec![0u32; (width * height) as usize];
        let mut pixels = vec![0u32; (width * height) as usize];
        let mut annotation = Annotation::new(Tool::Rect, (10.0, 10.0), 1.0);
        annotation.update_end((30.0, 30.0));

        {
            let mut cache = TextCache::new();
            let mut canvas = Canvas::new(&mut pixels, width, height);
            draw_annotations(
                &mut canvas,
                &source,
                width,
                height,
                &[annotation],
                None,
                View::new(1.0, 1.0, -5.0, -5.0),
                &mut cache,
            );
        }

        assert_eq!(pixels[5 * width as usize + 15], ANNOTATION_COLOR);
        assert_ne!(pixels[15 * width as usize + 15], ANNOTATION_COLOR);
    }

    #[test]
    fn short_and_zero_length_arrows_do_not_panic() {
        let (width, height) = (64u32, 64u32);
        let source = gradient(width, height);

        for end in [(12.0, 13.0), (10.0, 10.0), (10.5, 10.2)] {
            let mut pixels = source.clone();
            let mut annotation = Annotation::new(Tool::Arrow, (10.0, 10.0), 1.5);
            annotation.update_end(end);
            let mut cache = TextCache::new();
            let mut canvas = Canvas::new(&mut pixels, width, height);
            draw_annotations(
                &mut canvas,
                &source,
                width,
                height,
                &[annotation],
                None,
                View::identity(),
                &mut cache,
            );
        }
    }

    #[test]
    fn text_annotation_renders_in_its_color() {
        let (width, height) = (200u32, 160u32);
        let source = gradient(width, height);
        let mut pixels = source.clone();
        let mut cache = TextCache::new();

        let empty = Annotation::new(Tool::Text, (40.0, 40.0), 1.0);
        assert!(!empty.is_meaningful(), "空文字不应保留");
        assert_eq!(empty.font_size, text::DEFAULT_FONT_SIZE);

        let mut annotation = empty;
        annotation.text = "标注".to_string();
        annotation.color = 0x003B82F6;
        assert!(annotation.is_meaningful());

        let bounds = annotation.text_rect(&mut cache).expect("应当能测量文字尺寸");
        assert!(bounds.width() > 0 && bounds.height() > 0);

        {
            let mut canvas = Canvas::new(&mut pixels, width, height);
            draw_annotations(
                &mut canvas,
                &source,
                width,
                height,
                &[annotation],
                None,
                View::identity(),
                &mut cache,
            );
        }

        // 文字被抗锯齿混色，完全覆盖的像素写入指定颜色
        let painted = pixels.iter().filter(|&&pixel| pixel == 0x003B82F6).count();
        assert!(painted > 0, "文字应当以指定颜色绘制");
    }

    #[test]
    fn text_respects_clip_and_larger_font() {
        let (width, height) = (120u32, 120u32);
        let source = vec![0u32; (width * height) as usize];
        let mut pixels = source.clone();
        let mut cache = TextCache::new();

        let mut annotation = Annotation::new(Tool::Text, (100.0, 100.0), 1.0);
        annotation.text = "A".to_string();
        annotation.font_size = 40;

        {
            let mut canvas = Canvas::new(&mut pixels, width, height);
            canvas.set_clip(Some(Rect::new(0, 0, 60, 120)));
            draw_annotations(
                &mut canvas,
                &source,
                width,
                height,
                &[annotation],
                None,
                View::identity(),
                &mut cache,
            );
        }

        // 文字块位于裁剪区之外，不应有任何像素被写入
        assert!(pixels.iter().all(|&pixel| pixel == 0));
    }
}
