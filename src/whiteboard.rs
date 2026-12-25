//! 独立白板窗口：顶部工具栏 + 白色画布。
//!
//! 默认窗口大小 800×512（逻辑像素），可自由缩放。支持画笔、矩形、椭圆、箭头、
//! 橡皮擦，6 色调色板，撤销、清空、保存 PNG、复制到剪贴板。

use std::num::NonZeroU32;
use std::rc::Rc;

use anyhow::{Result, anyhow};
use image::RgbaImage;
use winit::dpi::LogicalSize;
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, NamedKey};
use winit::window::{CursorIcon, Window, WindowId};

use crate::annotate::COLORS;
use crate::canvas::{ACCENT, Canvas, Point, Rect};
use crate::capture;
use crate::i18n::{self, Key as MsgKey};

pub const DEFAULT_WIDTH: f64 = 800.0;
pub const DEFAULT_HEIGHT: f64 = 512.0;
const MIN_WIDTH: f64 = 420.0;
const MIN_HEIGHT: f64 = 240.0;
/// 顶部工具栏高度（逻辑像素）。
const TOOLBAR_HEIGHT: f64 = 52.0;

const BG: u32 = 0x00FFFFFF;
const PANEL: u32 = 0x00F7F8FA;
const PANEL_BORDER: u32 = 0x00D2D8E2;
const ICON: u32 = 0x002F3540;
const HOVER: u32 = 0x00E7ECF4;
const DISABLED: u32 = 0x00AEB5C1;
const SEPARATOR: u32 = 0x00DEE3EB;
const WHITE: u32 = 0x00FFFFFF;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Pen,
    Rect,
    Ellipse,
    Arrow,
    Eraser,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Tool(Tool),
    Color(u32),
    Undo,
    Clear,
    Save,
    Copy,
}

const BUTTONS: [Button; 15] = [
    Button::Tool(Tool::Pen),
    Button::Tool(Tool::Rect),
    Button::Tool(Tool::Ellipse),
    Button::Tool(Tool::Arrow),
    Button::Tool(Tool::Eraser),
    Button::Color(COLORS[0]),
    Button::Color(COLORS[1]),
    Button::Color(COLORS[2]),
    Button::Color(COLORS[3]),
    Button::Color(COLORS[4]),
    Button::Color(COLORS[5]),
    Button::Undo,
    Button::Clear,
    Button::Save,
    Button::Copy,
];

#[derive(Clone, Copy, Debug)]
pub struct Slot {
    pub rect: Rect,
    pub button: Button,
}

#[derive(Clone, Debug)]
pub struct Toolbar {
    pub rect: Rect,
    pub slots: Vec<Slot>,
    separators: Vec<i64>,
}

/// 工具栏固定在窗口顶部，按钮从左向右排列；分隔线位于工具组与颜色组之后。
pub fn layout(width: u32, ui: f64) -> Toolbar {
    let button = 34.0 * ui;
    let gap = 3.0 * ui;
    let separator = 9.0 * ui;
    let padding = 6.0 * ui;
    let height = (TOOLBAR_HEIGHT * ui).round().max(1.0) as i64;
    let top = ((height as f64 - button) / 2.0).max(0.0);

    let mut slots = Vec::with_capacity(BUTTONS.len());
    let mut separators = Vec::new();
    let mut cursor_x = padding;

    for (index, &kind) in BUTTONS.iter().enumerate() {
        slots.push(Slot {
            rect: Rect::new(
                cursor_x.round() as i64,
                top.round() as i64,
                (cursor_x + button).round() as i64,
                (top + button).round() as i64,
            ),
            button: kind,
        });
        cursor_x += button + gap;
        // 工具组（索引 4）和颜色组（索引 10）之后插入分隔线
        if index == 4 || index == 10 {
            separators.push((cursor_x + separator / 2.0).round() as i64);
            cursor_x += separator;
        }
    }

    Toolbar {
        rect: Rect::new(0, 0, width as i64, height),
        slots,
        separators,
    }
}

pub fn button_at(toolbar: &Toolbar, point: Point) -> Option<Button> {
    toolbar
        .slots
        .iter()
        .find(|slot| slot.rect.contains(point))
        .map(|slot| slot.button)
}

#[derive(Clone, Debug)]
pub struct Stroke {
    pub tool: Tool,
    pub points: Vec<Point>,
    pub thickness: f64,
    pub color: u32,
}

impl Stroke {
    fn new(tool: Tool, start: Point, color: u32, ui: f64) -> Self {
        let thickness = match tool {
            Tool::Eraser => 18.0 * ui,
            Tool::Pen => 3.0 * ui,
            _ => 3.0 * ui,
        };
        Self {
            tool,
            points: vec![start],
            thickness,
            color,
        }
    }

    fn update_end(&mut self, point: Point) {
        if self.points.len() < 2 {
            self.points.push(point);
        } else {
            self.points[1] = point;
        }
    }

    fn push_point(&mut self, point: Point, min_distance: f64) {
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

    fn is_shape(&self) -> bool {
        matches!(self.tool, Tool::Rect | Tool::Ellipse | Tool::Arrow)
    }

    fn is_meaningful(&self) -> bool {
        if self.is_shape() {
            let Some((a, b)) = two_points(self) else {
                return false;
            };
            (a.0 - b.0).abs() >= 2.0 || (a.1 - b.1).abs() >= 2.0
        } else {
            !self.points.is_empty()
        }
    }

    fn effective_color(&self) -> u32 {
        match self.tool {
            Tool::Eraser => BG,
            _ => self.color,
        }
    }
}

fn two_points(stroke: &Stroke) -> Option<(Point, Point)> {
    match stroke.points.as_slice() {
        [a, b, ..] => Some((*a, *b)),
        _ => None,
    }
}

fn draw_stroke(canvas: &mut Canvas, stroke: &Stroke) {
    let color = stroke.effective_color();
    let thickness = stroke.thickness;

    match stroke.tool {
        Tool::Pen | Tool::Eraser => {
            if stroke.points.len() == 1 {
                canvas.circle_filled(stroke.points[0], thickness / 2.0, color);
            }
            for pair in stroke.points.windows(2) {
                canvas.line(pair[0], pair[1], thickness, color);
            }
        }
        Tool::Rect => {
            if let Some((a, b)) = two_points(stroke) {
                canvas.line((a.0, a.1), (b.0, a.1), thickness, color);
                canvas.line((b.0, a.1), (b.0, b.1), thickness, color);
                canvas.line((b.0, b.1), (a.0, b.1), thickness, color);
                canvas.line((a.0, b.1), (a.0, a.1), thickness, color);
            }
        }
        Tool::Ellipse => {
            if let Some((a, b)) = two_points(stroke) {
                let rect = Rect::from_points(a, b);
                canvas.ellipse(rect, thickness, color);
            }
        }
        Tool::Arrow => {
            if let Some((a, b)) = two_points(stroke) {
                draw_arrow(canvas, a, b, thickness, color);
            }
        }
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

/// 纯函数：把笔画渲染到白色背景缓冲区（不含工具栏），用于保存与复制。
pub fn render_board(width: u32, height: u32, strokes: &[Stroke]) -> Vec<u32> {
    let total = width as usize * height as usize;
    let mut pixels = vec![BG; total];
    let mut canvas = Canvas::new(&mut pixels, width, height);
    for stroke in strokes {
        draw_stroke(&mut canvas, stroke);
    }
    pixels
}

fn pixels_to_rgba(width: u32, height: u32, pixels: &[u32]) -> RgbaImage {
    let mut rgba = Vec::with_capacity(pixels.len() * 4);
    for &color in pixels {
        rgba.extend_from_slice(&[
            ((color >> 16) & 0xff) as u8,
            ((color >> 8) & 0xff) as u8,
            (color & 0xff) as u8,
            255,
        ]);
    }
    RgbaImage::from_raw(width, height, rgba).expect("白板像素尺寸匹配")
}

pub struct Whiteboard {
    window_id: WindowId,
    window: Rc<Window>,
    _context: softbuffer::Context<Rc<Window>>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    width: u32,
    height: u32,
    ui: f64,
    pixels: Vec<u32>,
    strokes: Vec<Stroke>,
    current: Option<Stroke>,
    tool: Tool,
    color: u32,
    hover: Option<Button>,
    pressed_button: Option<Button>,
    cursor: Point,
}

impl Whiteboard {
    pub fn open(event_loop: &ActiveEventLoop) -> Result<Self> {
        let attributes = Window::default_attributes()
            .with_title(i18n::t(MsgKey::TrayWhiteboard))
            .with_inner_size(LogicalSize::new(DEFAULT_WIDTH, DEFAULT_HEIGHT))
            .with_min_inner_size(LogicalSize::new(MIN_WIDTH, MIN_HEIGHT))
            .with_visible(false)
            .with_active(true);

        let window = Rc::new(event_loop.create_window(attributes)?);
        let context = softbuffer::Context::new(window.clone())
            .map_err(|error| anyhow!("{}: {error}", i18n::t(MsgKey::ErrSoftbufferInit)))?;
        let surface = softbuffer::Surface::new(&context, window.clone())
            .map_err(|error| anyhow!("{}: {error}", i18n::t(MsgKey::ErrSoftbufferSurface)))?;

        let inner = window.inner_size();
        let ui = window.scale_factor();

        window.set_cursor(CursorIcon::Crosshair);
        window.set_visible(true);
        window.focus_window();
        window.request_redraw();

        Ok(Self {
            window_id: window.id(),
            window,
            _context: context,
            surface,
            width: inner.width,
            height: inner.height,
            ui,
            pixels: Vec::new(),
            strokes: Vec::new(),
            current: None,
            tool: Tool::Pen,
            color: COLORS[0],
            hover: None,
            pressed_button: None,
            cursor: (-1.0, -1.0),
        })
    }

    pub fn id(&self) -> WindowId {
        self.window_id
    }

    pub fn focus(&self) {
        self.window.focus_window();
    }

    pub fn on_resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.window.request_redraw();
    }

    fn toolbar(&self) -> Toolbar {
        layout(self.width, self.ui)
    }

    fn in_drawing_area(&self, point: Point) -> bool {
        let bar = self.toolbar();
        point.1 >= bar.rect.y1 as f64
            && point.0 >= 0.0
            && point.1 >= 0.0
            && point.0 < self.width as f64
            && point.1 < self.height as f64
    }

    pub fn on_move(&mut self, x: f64, y: f64) {
        self.cursor = (x, y);
        let bar = self.toolbar();
        let over_toolbar = bar.rect.contains(self.cursor);
        self.hover = button_at(&bar, self.cursor);
        self.window.set_cursor(if over_toolbar {
            CursorIcon::Default
        } else {
            CursorIcon::Crosshair
        });

        if let Some(current) = self.current.as_mut() {
            if current.is_shape() {
                current.update_end((x, y));
            } else {
                current.push_point((x, y), 1.2 * self.ui);
            }
        }
        self.window.request_redraw();
    }

    pub fn on_cursor_left(&mut self) {
        self.hover = None;
        self.window.request_redraw();
    }

    pub fn on_press(&mut self) {
        let bar = self.toolbar();
        if bar.rect.contains(self.cursor) {
            self.pressed_button = button_at(&bar, self.cursor);
            return;
        }
        self.pressed_button = None;
        if self.in_drawing_area(self.cursor) {
            self.current = Some(Stroke::new(
                self.tool,
                self.cursor,
                self.color,
                self.ui,
            ));
            self.window.request_redraw();
        }
    }

    pub fn on_release(&mut self) {
        if let Some(button) = self.pressed_button.take() {
            let bar = self.toolbar();
            if button_at(&bar, self.cursor) == Some(button) {
                self.click(button);
            }
            self.window.request_redraw();
            return;
        }
        if let Some(current) = self.current.take()
            && current.is_meaningful()
        {
            self.strokes.push(current);
        }
        let bar = self.toolbar();
        self.hover = button_at(&bar, self.cursor);
        self.window.request_redraw();
    }

    pub fn on_key(&mut self, key: &Key, ctrl: bool) {
        match key {
            Key::Character(chars) if ctrl => {
                let text = chars.as_str();
                if text.eq_ignore_ascii_case("z") {
                    self.undo();
                } else if text.eq_ignore_ascii_case("s") {
                    self.save();
                } else if text.eq_ignore_ascii_case("c") {
                    self.copy();
                }
            }
            // Esc 取消当前笔画 / 清空悬停态
            Key::Named(NamedKey::Escape) => {
                self.current = None;
                self.hover = None;
                self.pressed_button = None;
                self.window.request_redraw();
            }
            _ => {}
        }
    }

    fn click(&mut self, button: Button) {
        match button {
            Button::Tool(tool) => {
                self.tool = tool;
                self.current = None;
            }
            Button::Color(color) => {
                self.color = color;
            }
            Button::Undo => self.undo(),
            Button::Clear => {
                self.strokes.clear();
                self.current = None;
            }
            Button::Save => self.save(),
            Button::Copy => self.copy(),
        }
        self.window.request_redraw();
    }

    fn undo(&mut self) {
        self.strokes.pop();
        self.current = None;
        self.window.request_redraw();
    }

    fn build_image(&self) -> RgbaImage {
        let pixels = render_board(self.width, self.height, &self.strokes);
        pixels_to_rgba(self.width, self.height, &pixels)
    }

    fn save(&self) {
        let image = self.build_image();
        match capture::save_png_prefixed(&image, i18n::t(MsgKey::TrayWhiteboard)) {
            Ok(path) => {
                println!("白板已保存: {}", path.display());
                capture::beep(true);
            }
            Err(error) => {
                eprintln!("白板保存失败: {error:#}");
                capture::beep(false);
                capture::show_error(&format!("{}\n{error:#}", i18n::t(MsgKey::ErrWhiteboardSave)));
            }
        }
    }

    fn copy(&self) {
        let image = self.build_image();
        match capture::copy_image(&image) {
            Ok(()) => capture::beep(true),
            Err(error) => {
                eprintln!("白板复制到剪贴板失败: {error:#}");
                capture::beep(false);
                capture::show_error(&format!("{}\n{error:#}", i18n::t(MsgKey::ErrCopyFailed)));
            }
        }
    }

    pub fn repaint(&mut self) {
        let size = self.window.inner_size();
        let (ww, wh) = (size.width, size.height);
        if ww == 0 || wh == 0 {
            return;
        }
        self.width = ww;
        self.height = wh;

        let total = ww as usize * wh as usize;
        self.pixels.clear();
        self.pixels.resize(total, BG);

        let bar = self.toolbar();
        {
            let mut canvas = Canvas::new(&mut self.pixels, ww, wh);
            canvas.set_clip(Some(Rect::new(0, bar.rect.y1, ww as i64, wh as i64)));
            for stroke in &self.strokes {
                draw_stroke(&mut canvas, stroke);
            }
            if let Some(current) = &self.current {
                draw_stroke(&mut canvas, current);
            }
        }
        {
            let mut canvas = Canvas::new(&mut self.pixels, ww, wh);
            paint_toolbar(
                &mut canvas,
                &bar,
                self.tool,
                self.hover,
                !self.strokes.is_empty(),
                self.color,
                self.ui,
            );
        }

        let (Some(w), Some(h)) = (NonZeroU32::new(ww), NonZeroU32::new(wh)) else {
            return;
        };
        if self.surface.resize(w, h).is_err() {
            return;
        }
        let Ok(mut buffer) = self.surface.buffer_mut() else {
            return;
        };
        let n = buffer.len().min(self.pixels.len());
        buffer[..n].copy_from_slice(&self.pixels[..n]);
        let _ = buffer.present();
    }
}

fn paint_toolbar(
    canvas: &mut Canvas,
    bar: &Toolbar,
    active: Tool,
    hover: Option<Button>,
    undo_enabled: bool,
    selected_color: u32,
    ui: f64,
) {
    canvas.fill_rect(bar.rect, PANEL);
    let border = (1.0 * ui).round().max(1.0) as i64;
    canvas.fill_rect(
        Rect::new(
            bar.rect.x0,
            bar.rect.y1 - border,
            bar.rect.x1,
            bar.rect.y1,
        ),
        PANEL_BORDER,
    );

    for slot in &bar.slots {
        let active_tool = matches!(slot.button, Button::Tool(tool) if tool == active);
        let disabled = slot.button == Button::Undo && !undo_enabled;
        let hovered = hover == Some(slot.button) && !disabled;

        if active_tool {
            canvas.fill_round_rect(slot.rect, 6.0 * ui, ACCENT);
        } else if hovered {
            canvas.fill_round_rect(slot.rect, 6.0 * ui, HOVER);
        }

        let color = if active_tool {
            WHITE
        } else if disabled {
            DISABLED
        } else {
            ICON
        };
        paint_icon(canvas, slot.button, slot.rect, color, selected_color, ui);
    }

    let separator_width = (1.0 * ui).round().max(1.0) as i64;
    let separator_top = bar.rect.y0 + (10.0 * ui).round() as i64;
    let separator_bottom = bar.rect.y1 - (10.0 * ui).round() as i64;
    for &x in &bar.separators {
        canvas.fill_rect(
            Rect::new(x, separator_top, x + separator_width, separator_bottom),
            SEPARATOR,
        );
    }
}

fn paint_icon(
    canvas: &mut Canvas,
    button: Button,
    rect: Rect,
    color: u32,
    selected_color: u32,
    ui: f64,
) {
    let cx = (rect.x0 + rect.x1) as f64 / 2.0;
    let cy = (rect.y0 + rect.y1) as f64 / 2.0;
    let stroke = 2.0 * ui;

    match button {
        Button::Tool(Tool::Pen) => {
            canvas.line(
                (cx - 6.5 * ui, cy + 6.5 * ui),
                (cx + 5.5 * ui, cy - 5.5 * ui),
                2.2 * ui,
                color,
            );
            canvas.circle_filled((cx - 6.5 * ui, cy + 6.5 * ui), 1.7 * ui, color);
        }
        Button::Tool(Tool::Rect) => {
            let area = Rect::new(
                (cx - 7.0 * ui).round() as i64,
                (cy - 5.5 * ui).round() as i64,
                (cx + 7.0 * ui).round() as i64,
                (cy + 5.5 * ui).round() as i64,
            );
            canvas.stroke_round_rect(area, 1.5 * ui, stroke, color);
        }
        Button::Tool(Tool::Ellipse) => {
            let area = Rect::new(
                (cx - 7.0 * ui).round() as i64,
                (cy - 5.5 * ui).round() as i64,
                (cx + 7.0 * ui).round() as i64,
                (cy + 5.5 * ui).round() as i64,
            );
            canvas.ellipse(area, stroke, color);
        }
        Button::Tool(Tool::Arrow) => {
            let a = (cx - 6.5 * ui, cy + 6.0 * ui);
            let b = (cx + 6.5 * ui, cy - 6.0 * ui);
            canvas.line(a, b, stroke, color);
            let angle = (b.1 - a.1).atan2(b.0 - a.0);
            let head = 4.8 * ui;
            for side in [-1.0, 1.0] {
                let wing_angle = angle + std::f64::consts::PI + side * 0.6;
                let wing = (b.0 + wing_angle.cos() * head, b.1 + wing_angle.sin() * head);
                canvas.line(b, wing, stroke, color);
            }
        }
        Button::Tool(Tool::Eraser) => {
            // 倾斜的橡皮擦轮廓：菱形圆角矩形
            let a = (cx - 6.0 * ui, cy + 1.5 * ui);
            let b = (cx - 1.0 * ui, cy - 6.0 * ui);
            let c = (cx + 6.0 * ui, cy - 1.5 * ui);
            let d = (cx + 1.0 * ui, cy + 6.0 * ui);
            canvas.line(a, b, 1.8 * ui, color);
            canvas.line(b, c, 1.8 * ui, color);
            canvas.line(c, d, 1.8 * ui, color);
            canvas.line(d, a, 1.8 * ui, color);
            // 橡皮擦中部的分隔线
            let mid_ab = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
            let mid_cd = ((c.0 + d.0) / 2.0, (c.1 + d.1) / 2.0);
            canvas.line(mid_ab, mid_cd, 1.4 * ui, color);
        }
        Button::Color(swatch) => {
            let inset = 7.0 * ui;
            let area = Rect::new(
                (cx - inset).round() as i64,
                (cy - inset).round() as i64,
                (cx + inset).round() as i64,
                (cy + inset).round() as i64,
            );
            let radius = 4.0 * ui;
            canvas.fill_round_rect(area, radius, swatch);
            if swatch == selected_color {
                canvas.stroke_round_rect(area, radius, 2.0 * ui, ACCENT);
            } else {
                canvas.stroke_round_rect(area, radius, 1.0 * ui, PANEL_BORDER);
            }
        }
        Button::Undo => paint_undo(canvas, cx, cy, ui, color),
        Button::Clear => {
            // 垃圾桶图标：盖子 + 桶身 + 两条竖线
            let left = cx - 5.5 * ui;
            let right = cx + 5.5 * ui;
            canvas.line(
                (cx - 7.5 * ui, cy - 5.5 * ui),
                (cx + 7.5 * ui, cy - 5.5 * ui),
                stroke,
                color,
            );
            canvas.line(
                (cx - 2.5 * ui, cy - 5.5 * ui),
                (cx - 2.0 * ui, cy - 7.5 * ui),
                stroke,
                color,
            );
            canvas.line(
                (cx + 2.5 * ui, cy - 5.5 * ui),
                (cx + 2.0 * ui, cy - 7.5 * ui),
                stroke,
                color,
            );
            canvas.line((left, cy - 5.5 * ui), (left + 1.0 * ui, cy + 7.0 * ui), stroke, color);
            canvas.line((right, cy - 5.5 * ui), (right - 1.0 * ui, cy + 7.0 * ui), stroke, color);
            canvas.line(
                (left + 1.0 * ui, cy + 7.0 * ui),
                (right - 1.0 * ui, cy + 7.0 * ui),
                stroke,
                color,
            );
            canvas.line((cx - 2.0 * ui, cy - 2.0 * ui), (cx - 1.5 * ui, cy + 4.0 * ui), 1.4 * ui, color);
            canvas.line((cx + 2.0 * ui, cy - 2.0 * ui), (cx + 1.5 * ui, cy + 4.0 * ui), 1.4 * ui, color);
        }
        Button::Save => paint_save(canvas, cx, cy, ui, color),
        Button::Copy => {
            // 两张重叠的圆角矩形
            let back = Rect::new(
                (cx - 7.0 * ui).round() as i64,
                (cy - 7.0 * ui).round() as i64,
                (cx + 3.0 * ui).round() as i64,
                (cy + 3.0 * ui).round() as i64,
            );
            let front = Rect::new(
                (cx - 3.0 * ui).round() as i64,
                (cy - 3.0 * ui).round() as i64,
                (cx + 7.0 * ui).round() as i64,
                (cy + 7.0 * ui).round() as i64,
            );
            canvas.stroke_round_rect(back, 2.0 * ui, 1.6 * ui, color);
            canvas.stroke_round_rect(front, 2.0 * ui, 1.6 * ui, color);
        }
    }
}

fn paint_undo(canvas: &mut Canvas, cx: f64, cy: f64, ui: f64, color: u32) {
    let stroke = 2.0 * ui;
    let mid_y = cy - 2.0 * ui;
    let head_x = cx - 7.0 * ui;

    canvas.line(
        (cx - 2.0 * ui, mid_y - 5.0 * ui),
        (head_x, mid_y),
        stroke,
        color,
    );
    canvas.line(
        (head_x, mid_y),
        (cx - 2.0 * ui, mid_y + 5.0 * ui),
        stroke,
        color,
    );
    canvas.line(
        (cx - 2.0 * ui, mid_y),
        (cx + 3.0 * ui, mid_y),
        stroke,
        color,
    );

    let center = (cx + 3.0 * ui, mid_y + 4.0 * ui);
    let radius = 4.0 * ui;
    let point_at = |angle: f64| {
        (
            center.0 + radius * angle.cos(),
            center.1 + radius * angle.sin(),
        )
    };
    let mut previous = point_at(-std::f64::consts::FRAC_PI_2);
    for step in 1..=12 {
        let angle = -std::f64::consts::FRAC_PI_2 + std::f64::consts::PI * step as f64 / 12.0;
        let point = point_at(angle);
        canvas.line(previous, point, stroke, color);
        previous = point;
    }
}

fn paint_save(canvas: &mut Canvas, cx: f64, cy: f64, ui: f64, color: u32) {
    let stroke = 2.0 * ui;
    canvas.line((cx, cy - 7.0 * ui), (cx, cy + 3.0 * ui), stroke, color);
    canvas.line(
        (cx - 4.5 * ui, cy - 1.5 * ui),
        (cx, cy + 3.0 * ui),
        stroke,
        color,
    );
    canvas.line(
        (cx + 4.5 * ui, cy - 1.5 * ui),
        (cx, cy + 3.0 * ui),
        stroke,
        color,
    );
    canvas.line(
        (cx - 7.0 * ui, cy + 7.0 * ui),
        (cx + 7.0 * ui, cy + 7.0 * ui),
        stroke,
        color,
    );
    canvas.line(
        (cx - 7.0 * ui, cy + 4.5 * ui),
        (cx - 7.0 * ui, cy + 7.0 * ui),
        stroke,
        color,
    );
    canvas.line(
        (cx + 7.0 * ui, cy + 4.5 * ui),
        (cx + 7.0 * ui, cy + 7.0 * ui),
        stroke,
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_window_size_is_800x512() {
        assert_eq!(DEFAULT_WIDTH, 800.0);
        assert_eq!(DEFAULT_HEIGHT, 512.0);
        let size = LogicalSize::new(DEFAULT_WIDTH, DEFAULT_HEIGHT);
        assert_eq!((size.width, size.height), (800.0, 512.0));
    }

    #[test]
    fn toolbar_fits_within_default_width_and_buttons_do_not_overlap() {
        let bar = layout(800, 1.0);
        assert_eq!(bar.slots.len(), BUTTONS.len());
        assert_eq!(bar.separators.len(), 2);
        for slot in &bar.slots {
            assert!(slot.rect.x0 >= 0);
            assert!(slot.rect.y0 >= 0);
            assert!(slot.rect.x1 <= 800, "按钮 {:?} 超出默认宽度", slot.button);
            assert!(slot.rect.y1 <= bar.rect.y1);
        }
        for pair in bar.slots.windows(2) {
            assert!(pair[0].rect.x1 <= pair[1].rect.x0, "按钮重叠");
        }
    }

    #[test]
    fn hit_test_finds_buttons() {
        let bar = layout(800, 1.0);
        for slot in &bar.slots {
            let center = (
                (slot.rect.x0 + slot.rect.x1) as f64 / 2.0,
                (slot.rect.y0 + slot.rect.y1) as f64 / 2.0,
            );
            assert_eq!(button_at(&bar, center), Some(slot.button));
        }
        assert_eq!(button_at(&bar, (5.0, 500.0)), None);
    }

    #[test]
    fn render_board_draws_pen_stroke_on_white() {
        let mut pen = Stroke::new(Tool::Pen, (10.0, 10.0), COLORS[0], 1.0);
        pen.update_end((50.0, 10.0));
        let pixels = render_board(100, 60, &[pen]);

        assert_eq!(pixels[0], BG);
        assert_eq!(pixels[10 * 100 + 30], COLORS[0]);
        assert_eq!(pixels[40 * 100 + 30], BG);
    }

    #[test]
    fn eraser_paints_white_over_existing_stroke() {
        let mut pen = Stroke::new(Tool::Pen, (10.0, 20.0), COLORS[0], 1.0);
        pen.update_end((80.0, 20.0));
        let mut eraser = Stroke::new(Tool::Eraser, (40.0, 20.0), COLORS[3], 1.0);
        eraser.update_end((60.0, 20.0));

        let pixels = render_board(100, 40, &[pen, eraser]);

        // 橡皮擦覆盖处为白色，未被覆盖的画笔处保留颜色
        assert_eq!(pixels[20 * 100 + 50], BG);
        assert_eq!(pixels[20 * 100 + 15], COLORS[0]);
    }

    #[test]
    fn shape_strokes_are_meaningful_only_when_large_enough() {
        let mut tiny = Stroke::new(Tool::Rect, (10.0, 10.0), COLORS[0], 1.0);
        tiny.update_end((10.5, 10.5));
        assert!(!tiny.is_meaningful());

        let mut rect = Stroke::new(Tool::Rect, (10.0, 10.0), COLORS[0], 1.0);
        rect.update_end((60.0, 40.0));
        assert!(rect.is_meaningful());
        let pixels = render_board(100, 60, &[rect]);
        assert_eq!(pixels[10 * 100 + 30], COLORS[0]);
    }

    #[test]
    fn undo_and_clear_operate_on_stroke_list() {
        let mut strokes = vec![
            Stroke::new(Tool::Pen, (10.0, 10.0), COLORS[0], 1.0),
            Stroke::new(Tool::Pen, (20.0, 20.0), COLORS[0], 1.0),
        ];
        strokes.pop();
        assert_eq!(strokes.len(), 1);
        strokes.clear();
        assert!(strokes.is_empty());
    }
}
