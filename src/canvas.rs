pub type Point = (f64, f64);

pub const ACCENT: u32 = 0x003B82F6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x0: i64,
    pub y0: i64,
    pub x1: i64,
    pub y1: i64,
}

impl Rect {
    pub const fn new(x0: i64, y0: i64, x1: i64, y1: i64) -> Self {
        Self { x0, y0, x1, y1 }
    }

    pub fn from_points(a: Point, b: Point) -> Self {
        Self {
            x0: a.0.min(b.0).floor() as i64,
            y0: a.1.min(b.1).floor() as i64,
            x1: a.0.max(b.0).ceil() as i64,
            y1: a.1.max(b.1).ceil() as i64,
        }
    }

    pub fn width(&self) -> i64 {
        (self.x1 - self.x0).max(0)
    }

    pub fn height(&self) -> i64 {
        (self.y1 - self.y0).max(0)
    }

    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    pub fn contains(&self, p: Point) -> bool {
        p.0 >= self.x0 as f64
            && p.0 < self.x1 as f64
            && p.1 >= self.y0 as f64
            && p.1 < self.y1 as f64
    }

    pub fn contains_px(&self, x: i64, y: i64) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }

    pub fn clamp_to(&self, width: u32, height: u32) -> Rect {
        let x0 = self.x0.clamp(0, width as i64);
        let y0 = self.y0.clamp(0, height as i64);
        Rect {
            x0,
            y0,
            x1: self.x1.clamp(x0, width as i64),
            y1: self.y1.clamp(y0, height as i64),
        }
    }

    pub fn intersect(&self, other: Rect) -> Option<Rect> {
        let rect = Rect {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        };
        (!rect.is_empty()).then_some(rect)
    }

    pub fn expand(&self, amount: i64) -> Rect {
        Rect {
            x0: self.x0 - amount,
            y0: self.y0 - amount,
            x1: self.x1 + amount,
            y1: self.y1 + amount,
        }
    }
}

/// 32 位 0RGB 像素缓冲区上的绘图上下文，带可选的像素裁剪区。
pub struct Canvas<'a> {
    pixels: &'a mut [u32],
    pub width: u32,
    pub height: u32,
    clip: Option<Rect>,
}

impl<'a> Canvas<'a> {
    pub fn new(pixels: &'a mut [u32], width: u32, height: u32) -> Self {
        Self {
            pixels,
            width,
            height,
            clip: None,
        }
    }

    pub fn set_clip(&mut self, clip: Option<Rect>) {
        self.clip = clip;
    }

    pub fn blend(&mut self, x: i64, y: i64, color: u32, alpha: u8) {
        if alpha == 0 || x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
            return;
        }
        if let Some(clip) = self.clip
            && !clip.contains_px(x, y)
        {
            return;
        }

        let index = y as usize * self.width as usize + x as usize;
        if alpha == 255 {
            self.pixels[index] = color;
            return;
        }

        let a = alpha as u32;
        let base = self.pixels[index];
        let channel = |shift: u32| {
            let b = (base >> shift) & 0xff;
            let c = (color >> shift) & 0xff;
            (b * (255 - a) + c * a + 127) / 255
        };
        self.pixels[index] = (channel(16) << 16) | (channel(8) << 8) | channel(0);
    }

    pub fn fill_rect(&mut self, rect: Rect, color: u32) {
        let bounds = Rect::new(0, 0, self.width as i64, self.height as i64);
        let mut area = rect.clamp_to(self.width, self.height);
        if let Some(clip) = self.clip {
            let Some(intersection) = area.intersect(clip) else {
                return;
            };
            area = intersection;
        }
        let Some(area) = area.intersect(bounds) else {
            return;
        };

        for y in area.y0..area.y1 {
            let row = y as usize * self.width as usize;
            for x in area.x0..area.x1 {
                self.pixels[row + x as usize] = color;
            }
        }
    }

    pub fn fill_round_rect(&mut self, rect: Rect, radius: f64, color: u32) {
        let radius = radius
            .min(rect.width().min(rect.height()) as f64 / 2.0)
            .max(0.0);
        let (x0, y0, x1, y1) = (
            rect.x0 as f64,
            rect.y0 as f64,
            rect.x1 as f64,
            rect.y1 as f64,
        );

        for y in rect.y0 - 1..rect.y1 + 1 {
            let py = y as f64 + 0.5;
            for x in rect.x0 - 1..rect.x1 + 1 {
                let px = x as f64 + 0.5;
                let distance = round_rect_distance(px, py, x0, y0, x1, y1, radius);
                let coverage = (0.5 - distance).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.blend(x, y, color, (coverage * 255.0).round() as u8);
                }
            }
        }
    }

    pub fn stroke_round_rect(&mut self, rect: Rect, radius: f64, thickness: f64, color: u32) {
        let radius = radius
            .min(rect.width().min(rect.height()) as f64 / 2.0)
            .max(0.0);
        let half = thickness.max(1.0) / 2.0;
        let (x0, y0, x1, y1) = (
            rect.x0 as f64,
            rect.y0 as f64,
            rect.x1 as f64,
            rect.y1 as f64,
        );

        for y in rect.y0 - 2..rect.y1 + 2 {
            let py = y as f64 + 0.5;
            for x in rect.x0 - 2..rect.x1 + 2 {
                let px = x as f64 + 0.5;
                let distance = round_rect_distance(px, py, x0, y0, x1, y1, radius).abs();
                let coverage = (half + 0.5 - distance).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.blend(x, y, color, (coverage * 255.0).round() as u8);
                }
            }
        }
    }

    pub fn line(&mut self, a: Point, b: Point, thickness: f64, color: u32) {
        let radius = thickness.max(1.0) / 2.0;
        let min_x = (a.0.min(b.0) - radius - 1.0).floor() as i64;
        let max_x = (a.0.max(b.0) + radius + 1.0).ceil() as i64;
        let min_y = (a.1.min(b.1) - radius - 1.0).floor() as i64;
        let max_y = (a.1.max(b.1) + radius + 1.0).ceil() as i64;

        for y in min_y..=max_y {
            let py = y as f64 + 0.5;
            for x in min_x..=max_x {
                let px = x as f64 + 0.5;
                let distance = point_segment_distance((px, py), a, b);
                let coverage = (radius + 0.5 - distance).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.blend(x, y, color, (coverage * 255.0).round() as u8);
                }
            }
        }
    }

    pub fn ellipse(&mut self, rect: Rect, thickness: f64, color: u32) {
        let radius_x = rect.width() as f64 / 2.0;
        let radius_y = rect.height() as f64 / 2.0;
        if radius_x < 0.5 || radius_y < 0.5 {
            return;
        }
        let center = (
            (rect.x0 + rect.x1) as f64 / 2.0,
            (rect.y0 + rect.y1) as f64 / 2.0,
        );
        let steps = ((radius_x.max(radius_y) * 2.0) as usize).clamp(32, 256);
        let point_at = |angle: f64| {
            (
                center.0 + radius_x * angle.cos(),
                center.1 + radius_y * angle.sin(),
            )
        };
        let mut previous = point_at(0.0);
        for step in 1..=steps {
            let angle = step as f64 / steps as f64 * std::f64::consts::TAU;
            let point = point_at(angle);
            self.line(previous, point, thickness, color);
            previous = point;
        }
    }

    pub fn circle_filled(&mut self, center: Point, radius: f64, color: u32) {
        let min_x = (center.0 - radius - 1.0).floor() as i64;
        let max_x = (center.0 + radius + 1.0).ceil() as i64;
        let min_y = (center.1 - radius - 1.0).floor() as i64;
        let max_y = (center.1 + radius + 1.0).ceil() as i64;

        for y in min_y..=max_y {
            let dy = y as f64 + 0.5 - center.1;
            for x in min_x..=max_x {
                let dx = x as f64 + 0.5 - center.0;
                let distance = (dx * dx + dy * dy).sqrt() - radius;
                let coverage = (0.5 - distance).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.blend(x, y, color, (coverage * 255.0).round() as u8);
                }
            }
        }
    }
}

fn round_rect_distance(px: f64, py: f64, x0: f64, y0: f64, x1: f64, y1: f64, radius: f64) -> f64 {
    let nearest_x = px.clamp(x0 + radius, x1 - radius);
    let nearest_y = py.clamp(y0 + radius, y1 - radius);
    let dx = px - nearest_x;
    let dy = py - nearest_y;
    (dx * dx + dy * dy).sqrt() - radius
}

fn point_segment_distance(point: Point, a: Point, b: Point) -> f64 {
    let abx = b.0 - a.0;
    let aby = b.1 - a.1;
    let length_squared = abx * abx + aby * aby;
    if length_squared <= f64::EPSILON {
        let dx = point.0 - a.0;
        let dy = point.1 - a.1;
        return (dx * dx + dy * dy).sqrt();
    }
    let t = (((point.0 - a.0) * abx + (point.1 - a.1) * aby) / length_squared).clamp(0.0, 1.0);
    let dx = point.0 - (a.0 + t * abx);
    let dy = point.1 - (a.1 + t * aby);
    (dx * dx + dy * dy).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_from_points_normalizes_and_rounds_outward() {
        let rect = Rect::from_points((10.4, 20.6), (5.2, 25.1));
        assert_eq!(rect, Rect::new(5, 20, 11, 26));
    }

    #[test]
    fn line_respects_clip() {
        let mut pixels = vec![0u32; 100 * 100];
        let mut canvas = Canvas::new(&mut pixels, 100, 100);
        canvas.set_clip(Some(Rect::new(0, 0, 50, 100)));
        canvas.line((10.0, 50.0), (90.0, 50.0), 8.0, 0x00FF0000);

        assert_eq!(pixels[50 * 100 + 25], 0x00FF0000);
        assert_eq!(pixels[50 * 100 + 75], 0x00000000);
        assert_eq!(pixels[10 * 100 + 25], 0x00000000);
    }

    #[test]
    fn round_rect_fill_covers_center_not_corner() {
        let mut pixels = vec![0u32; 100 * 100];
        let mut canvas = Canvas::new(&mut pixels, 100, 100);
        canvas.fill_round_rect(Rect::new(20, 20, 80, 80), 10.0, 0x0000FF00);

        assert_eq!(pixels[50 * 100 + 50], 0x0000FF00);
        assert_eq!(pixels[21 * 100 + 21], 0x00000000);
        assert_eq!(pixels[50 * 100 + 21], 0x0000FF00);
    }
}
