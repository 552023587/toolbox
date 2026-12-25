use std::num::NonZeroU32;
use std::rc::Rc;

use anyhow::{Result, anyhow};
use image::RgbaImage;
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::Ime;
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, NamedKey};
use winit::window::{CursorIcon, Window, WindowId, WindowLevel};

use crate::annotate::{self, Annotation, Tool, View};
use crate::canvas::{ACCENT, Canvas, Point, Rect};
use crate::capture::Capture;
use crate::i18n::{self, Key as MsgKey};
use crate::text::{self, TextCache};
use crate::toolbar::{self, Button, Toolbar};

const TOAST_BG: u32 = 0x00FFFFFF;
const TOAST_BORDER: u32 = 0x00D2D8E2;
const TOAST_TEXT: u32 = 0x002F3540;

pub enum Signal {
    None,
    Cancel,
    /// 完成：复制到剪贴板并保存到默认目录。
    Done(RgbaImage),
    /// 保存：由主流程弹出另存为对话框。
    SaveRequest(RgbaImage),
    /// 文字识别：由主流程在后台线程处理，编辑界面保持打开。
    Ocr(RgbaImage),
}

#[derive(Clone, Copy)]
enum Phase {
    Idle,
    Selecting { anchor: Point },
    Editing { selection: Rect },
}

pub struct Selection {
    window_id: WindowId,
    window: Rc<Window>,
    _context: softbuffer::Context<Rc<Window>>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    width: u32,
    height: u32,
    ui: f64,
    orig: Vec<u32>,
    dim: Vec<u32>,
    pixels: Vec<u32>,
    phase: Phase,
    cursor: (f64, f64),
    annotations: Vec<Annotation>,
    current: Option<Annotation>,
    tool: Option<Tool>,
    color: u32,
    hover: Option<Button>,
    pressed_button: Option<Button>,
    /// 新文字的默认字号（图像像素高度）。
    font_size: i32,
    /// 选中的文字标注索引。
    selected_text: Option<usize>,
    /// 正在输入的文字标注索引。
    editing_text: Option<usize>,
    /// 输入法组合中的文本（仅显示，不导出）。
    preedit: String,
    /// 进入编辑时的文本快照，Esc 取消本次编辑时恢复。
    edit_snapshot: String,
    /// 按下的文字标注（可能是拖动候选）。
    pressed_text: Option<usize>,
    text_press_at: Point,
    text_dragged: bool,
    /// IME 提交与按键字符可能重复投递，按来源排重。
    last_ime: String,
    last_key: String,
    cache: TextCache,
    /// 窗口顶部的小提示条，空字符串表示不显示。
    toast: String,
}

impl Selection {
    pub fn open(event_loop: &ActiveEventLoop, capture: Capture) -> Result<Self> {
        let attributes = Window::default_attributes()
            .with_title(i18n::t(MsgKey::TitleCapture))
            .with_decorations(false)
            .with_resizable(false)
            .with_visible(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_active(true)
            .with_position(PhysicalPosition::new(capture.x, capture.y))
            .with_inner_size(PhysicalSize::new(capture.width, capture.height));

        let window = Rc::new(event_loop.create_window(attributes)?);
        let inner = window.inner_size();
        if inner.width != capture.width || inner.height != capture.height {
            eprintln!(
                "截图窗口尺寸 {}x{} 与屏幕截图 {}x{} 不一致（缩放 {}）",
                inner.width,
                inner.height,
                capture.width,
                capture.height,
                window.scale_factor()
            );
        }

        let context = softbuffer::Context::new(window.clone())
            .map_err(|error| anyhow!("{}: {error}", i18n::t(MsgKey::ErrSoftbufferInit)))?;
        let surface = softbuffer::Surface::new(&context, window.clone())
            .map_err(|error| anyhow!("{}: {error}", i18n::t(MsgKey::ErrSoftbufferSurface)))?;

        let orig: Vec<u32> = capture
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|px| ((px[0] as u32) << 16) | ((px[1] as u32) << 8) | px[2] as u32)
            .collect();
        let dim: Vec<u32> = orig.iter().map(|&color| dim_color(color)).collect();

        let cursor = match (current_cursor_position(), window.inner_position()) {
            (Some((x, y)), Ok(origin)) => (x - origin.x as f64, y - origin.y as f64),
            _ => (-1.0, -1.0),
        };

        window.set_cursor(CursorIcon::Crosshair);
        window.set_ime_allowed(false);
        window.set_visible(true);
        window.focus_window();
        window.request_redraw();

        let ui = window.scale_factor();

        Ok(Self {
            window_id: window.id(),
            window,
            _context: context,
            surface,
            width: capture.width,
            height: capture.height,
            ui,
            orig,
            dim,
            pixels: Vec::new(),
            phase: Phase::Idle,
            cursor,
            annotations: Vec::new(),
            current: None,
            tool: None,
            color: annotate::ANNOTATION_COLOR,
            hover: None,
            pressed_button: None,
            font_size: text::DEFAULT_FONT_SIZE,
            selected_text: None,
            editing_text: None,
            preedit: String::new(),
            edit_snapshot: String::new(),
            pressed_text: None,
            text_press_at: (0.0, 0.0),
            text_dragged: false,
            last_ime: String::new(),
            last_key: String::new(),
            cache: TextCache::new(),
            toast: String::new(),
        })
    }

    pub fn id(&self) -> WindowId {
        self.window_id
    }

    /// 窗口句柄，用作模态对话框的 owner。
    pub fn hwnd(&self) -> *mut std::ffi::c_void {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match self.window.window_handle() {
            Ok(handle) => match handle.as_raw() {
                RawWindowHandle::Win32(win32) => win32.hwnd.get() as *mut std::ffi::c_void,
                _ => std::ptr::null_mut(),
            },
            Err(_) => std::ptr::null_mut(),
        }
    }

    pub fn focus(&self) {
        self.window.focus_window();
    }

    /// 在窗口顶部显示一条小提示（单行）。
    pub fn show_toast(&mut self, text: &str) {
        self.toast = text.replace('\n', " ");
        self.window.request_redraw();
    }

    pub fn clear_toast(&mut self) {
        if self.toast.is_empty() {
            return;
        }
        self.toast.clear();
        self.window.request_redraw();
    }

    pub fn on_move(&mut self, x: f64, y: f64) {
        self.cursor = (x, y);

        if matches!(self.phase, Phase::Editing { .. }) {
            let toolbar = self.toolbar();
            let over_toolbar = toolbar
                .as_ref()
                .map(|bar| bar.rect.contains(self.cursor))
                .unwrap_or(false);
            self.hover = toolbar
                .as_ref()
                .and_then(|bar| toolbar::button_at(bar, self.cursor));
            let over_text = self.text_at_cursor().is_some();
            let icon = if over_toolbar {
                CursorIcon::Default
            } else if self.editing_text.is_some() || over_text {
                CursorIcon::Text
            } else {
                CursorIcon::Crosshair
            };
            self.window.set_cursor(icon);

            let point = self.window_to_image(x, y);

            // 按住已有文字时，移动超过阈值视为拖动
            if let Some(index) = self.pressed_text {
                let dx = point.0 - self.text_press_at.0;
                let dy = point.1 - self.text_press_at.1;
                if !self.text_dragged && (dx * dx + dy * dy).sqrt() >= 4.0 * self.ui {
                    self.text_dragged = true;
                }
                if self.text_dragged
                    && let Some(annotation) = self.annotations.get_mut(index)
                {
                    annotation.points[0] = point;
                }
            } else if let Some(current) = self.current.as_mut() {
                match current.tool {
                    Tool::Pen => current.push_point(point, 1.2 * self.ui),
                    Tool::Mosaic => current.push_point(point, current.brush * 0.3),
                    _ => current.update_end(point),
                }
            }
        } else {
            self.window.set_cursor(CursorIcon::Crosshair);
        }

        self.window.request_redraw();
    }

    pub fn on_press(&mut self) -> Signal {
        match self.phase {
            Phase::Idle => {
                if self.cursor.0 >= 0.0 && self.cursor.1 >= 0.0 {
                    let anchor = self.window_to_image(self.cursor.0, self.cursor.1);
                    self.phase = Phase::Selecting { anchor };
                }
                Signal::None
            }
            Phase::Selecting { .. } => Signal::None,
            Phase::Editing { selection } => {
                let Some(bar) = self.toolbar() else {
                    return Signal::None;
                };
                if bar.rect.contains(self.cursor) {
                    self.pressed_button = toolbar::button_at(&bar, self.cursor);
                    return Signal::None;
                }
                self.pressed_button = None;

                if self.image_rect_to_window(selection).contains(self.cursor)
                    && let Some(tool) = self.tool
                {
                    let point = self.window_to_image(self.cursor.0, self.cursor.1);

                    if tool == Tool::Text {
                        // 切换目标前先提交正在编辑的文字
                        self.finalize_text_edit();
                        if let Some(index) = self.hit_text(point) {
                            // 点在已有文字上：选中并作为拖动候选，松手未移动则进入编辑
                            self.pressed_text = Some(index);
                            self.text_press_at = point;
                            self.text_dragged = false;
                            self.selected_text = Some(index);
                            if let Some(annotation) = self.annotations.get(index) {
                                self.color = annotation.color;
                                self.font_size = annotation.font_size;
                            }
                        } else {
                            self.finalize_text_edit();
                            let mut annotation = Annotation::new(tool, point, self.ui);
                            annotation.color = self.color;
                            annotation.font_size = self.font_size;
                            self.annotations.push(annotation);
                            let index = self.annotations.len() - 1;
                            self.selected_text = Some(index);
                            self.begin_text_edit(index);
                        }
                        self.window.request_redraw();
                        return Signal::None;
                    }

                    // 其它工具落笔前先提交文字编辑
                    self.finalize_text_edit();
                    self.selected_text = None;
                    let mut annotation = Annotation::new(tool, point, self.ui);
                    annotation.color = self.color;
                    self.current = Some(annotation);
                    self.window.request_redraw();
                }
                Signal::None
            }
        }
    }

    pub fn on_release(&mut self) -> Signal {
        match self.phase {
            Phase::Idle => Signal::None,
            Phase::Selecting { anchor } => {
                let point = self.window_to_image(self.cursor.0, self.cursor.1);
                let selection = Rect::from_points(anchor, point).clamp_to(self.width, self.height);
                if selection.width() < 3 || selection.height() < 3 {
                    self.phase = Phase::Idle;
                } else {
                    self.phase = Phase::Editing { selection };
                    self.tool = None;
                    self.annotations.clear();
                    self.current = None;
                    self.hover = None;
                    self.pressed_button = None;
                    self.selected_text = None;
                    self.editing_text = None;
                    self.pressed_text = None;
                    self.preedit.clear();
                    self.toast.clear();
                    self.cache.clear();
                    self.update_ime();
                }
                self.window.request_redraw();
                Signal::None
            }
            Phase::Editing { selection } => {
                if let Some(button) = self.pressed_button.take() {
                    let released_on = self
                        .toolbar()
                        .and_then(|bar| toolbar::button_at(&bar, self.cursor));
                    if released_on == Some(button) {
                        return self.click(button, selection);
                    }
                    self.window.request_redraw();
                    return Signal::None;
                }
                if let Some(index) = self.pressed_text.take() {
                    // 按下后移动过：只是把文字移到了新位置；未移动：进入编辑
                    if !self.text_dragged && self.editing_text != Some(index) {
                        self.begin_text_edit(index);
                    }
                    self.text_dragged = false;
                    self.hover = self
                        .toolbar()
                        .and_then(|bar| toolbar::button_at(&bar, self.cursor));
                    self.window.request_redraw();
                    return Signal::None;
                }
                if let Some(current) = self.current.take()
                    && current.is_meaningful()
                {
                    self.annotations.push(current);
                }
                self.hover = self
                    .toolbar()
                    .and_then(|bar| toolbar::button_at(&bar, self.cursor));
                self.window.request_redraw();
                Signal::None
            }
        }
    }

    pub fn on_right_click(&mut self) -> Signal {
        if self.editing_text.is_some() {
            // 编辑态下右键只取消本次文字编辑
            self.cancel_text_edit();
            self.window.request_redraw();
            return Signal::None;
        }
        Signal::Cancel
    }

    /// 取消本次编辑，恢复进入编辑前的内容。
    fn cancel_text_edit(&mut self) {
        let Some(index) = self.editing_text else {
            return;
        };
        if index < self.annotations.len() {
            if self.annotations[index].text.is_empty() && self.edit_snapshot.is_empty() {
                self.annotations.remove(index);
                self.selected_text = None;
            } else {
                self.annotations[index].text.clear();
                self.annotations[index].text.push_str(&self.edit_snapshot);
            }
        }
        self.preedit.clear();
        self.editing_text = None;
        self.update_ime();
    }

    pub fn on_key(&mut self, key: &Key, ctrl: bool, shift: bool, typed: Option<&str>) -> Signal {
        if self.editing_text.is_some() {
            return match key {
                Key::Named(NamedKey::Escape) => {
                    // 只取消本次文字编辑，不退出截图
                    self.cancel_text_edit();
                    self.window.request_redraw();
                    Signal::None
                }
                Key::Named(NamedKey::Enter) => {
                    if shift {
                        self.append_text("\n", false);
                    } else {
                        self.finalize_text_edit();
                        self.window.request_redraw();
                    }
                    Signal::None
                }
                Key::Named(NamedKey::Backspace) | Key::Named(NamedKey::Delete) => {
                    self.pop_char();
                    Signal::None
                }
                Key::Named(_) => Signal::None,
                Key::Character(chars) => {
                    if ctrl {
                        return self.handle_ctrl_key(chars.as_str());
                    }
                    // 输入法组合期间只接受组合结果，忽略物理按键
                    if self.preedit.is_empty() {
                        let source = typed.unwrap_or(chars.as_str());
                        self.append_text(source, false);
                    }
                    Signal::None
                }
                _ => Signal::None,
            };
        }

        if let Key::Named(NamedKey::Delete) = key {
            if let Some(index) = self.selected_text
                && index < self.annotations.len()
            {
                self.annotations.remove(index);
                self.selected_text = None;
                self.window.request_redraw();
            }
            return Signal::None;
        }

        match key {
            Key::Named(NamedKey::Escape) => Signal::Cancel,
            Key::Named(NamedKey::Enter) => self.finish_if_editing(),
            Key::Character(chars) if ctrl => self.handle_ctrl_key(chars.as_str()),
            _ => Signal::None,
        }
    }

    fn handle_ctrl_key(&mut self, key: &str) -> Signal {
        if key.eq_ignore_ascii_case("z") {
            if matches!(self.phase, Phase::Editing { .. }) {
                self.finalize_text_edit();
                self.annotations.pop();
                self.current = None;
                self.selected_text = None;
                self.window.request_redraw();
            }
            Signal::None
        } else if key.eq_ignore_ascii_case("s") {
            self.save_if_editing()
        } else {
            Signal::None
        }
    }

    fn finish_if_editing(&mut self) -> Signal {
        match self.phase {
            Phase::Editing { selection } => self.finish(selection),
            _ => Signal::None,
        }
    }

    fn save_if_editing(&mut self) -> Signal {
        match self.phase {
            Phase::Editing { selection } => self.request_save(selection),
            _ => Signal::None,
        }
    }

    fn click(&mut self, button: Button, selection: Rect) -> Signal {
        match button {
            Button::Tool(tool) => {
                self.finalize_text_edit();
                self.selected_text = None;
                self.tool = Some(tool);
                self.current = None;
                self.window.request_redraw();
                Signal::None
            }
            Button::Color(color) => {
                self.color = color;
                if let Some(index) = self.text_target()
                    && let Some(annotation) = self.annotations.get_mut(index)
                {
                    annotation.color = color;
                }
                self.window.request_redraw();
                Signal::None
            }
            Button::FontSmaller => {
                self.font_size = text::step_font_size(self.font_size, false);
                if let Some(index) = self.text_target()
                    && let Some(annotation) = self.annotations.get_mut(index)
                {
                    annotation.font_size = self.font_size;
                }
                self.window.request_redraw();
                Signal::None
            }
            Button::FontLarger => {
                self.font_size = text::step_font_size(self.font_size, true);
                if let Some(index) = self.text_target()
                    && let Some(annotation) = self.annotations.get_mut(index)
                {
                    annotation.font_size = self.font_size;
                }
                self.window.request_redraw();
                Signal::None
            }
            Button::Undo => {
                self.finalize_text_edit();
                self.annotations.pop();
                self.current = None;
                self.selected_text = None;
                self.window.request_redraw();
                Signal::None
            }
            Button::Save => self.request_save(selection),
            Button::Done => self.finish(selection),
            Button::Ocr => match self.build_image(selection) {
                Some(image) => Signal::Ocr(image),
                None => Signal::None,
            },
            Button::Cancel => Signal::Cancel,
        }
    }

    /// 颜色/字号按钮作用的对象：正在编辑的文字优先，其次是选中的文字。
    fn text_target(&self) -> Option<usize> {
        self.editing_text.or(self.selected_text)
    }

    /// 鼠标下的文字标注（仅文字工具下可命中）。
    fn text_at_cursor(&mut self) -> Option<usize> {
        let point = self.window_to_image(self.cursor.0, self.cursor.1);
        self.hit_text(point)
    }

    /// 从上层往下查找命中的文字标注。
    fn hit_text(&mut self, point: Point) -> Option<usize> {
        if self.tool != Some(Tool::Text) {
            return None;
        }
        for index in (0..self.annotations.len()).rev() {
            let annotation = self.annotations[index].clone();
            if annotation.tool != Tool::Text || annotation.text.is_empty() {
                continue;
            }
            let Some(rect) = annotation.text_rect(&mut self.cache) else {
                continue;
            };
            if rect.expand(3).contains(point) {
                return Some(index);
            }
        }
        None
    }

    fn begin_text_edit(&mut self, index: usize) {
        self.editing_text = Some(index);
        self.edit_snapshot = self
            .annotations
            .get(index)
            .map(|annotation| annotation.text.clone())
            .unwrap_or_default();
        self.preedit.clear();
        self.last_ime.clear();
        self.last_key.clear();
        self.update_ime();
    }

    /// 提交编辑中的文字：空文本直接丢弃。
    fn finalize_text_edit(&mut self) {
        let Some(index) = self.editing_text else {
            return;
        };
        self.editing_text = None;
        self.preedit.clear();

        if index < self.annotations.len() && self.annotations[index].text.is_empty() {
            self.annotations.remove(index);
            self.selected_text = match self.selected_text {
                Some(selected) if selected == index => None,
                Some(selected) if selected > index => Some(selected - 1),
                other => other,
            };
        }
        self.update_ime();
    }

    fn append_text(&mut self, text: &str, from_ime: bool) {
        if text.is_empty() {
            return;
        }
        // IME 提交与按键字符可能重复投递同一个字符
        if from_ime && text == self.last_key {
            return;
        }
        if !from_ime && text == self.last_ime {
            return;
        }

        let Some(index) = self.editing_text else {
            return;
        };
        if index >= self.annotations.len() {
            return;
        }
        self.annotations[index].text.push_str(text);
        if from_ime {
            self.last_ime = text.to_string();
            self.last_key.clear();
            self.preedit.clear();
        } else {
            self.last_key = text.to_string();
            self.last_ime.clear();
        }
        self.update_ime();
        self.window.request_redraw();
    }

    fn pop_char(&mut self) {
        let Some(index) = self.editing_text else {
            return;
        };
        // 组合中的文本由输入法处理退格
        if !self.preedit.is_empty() || index >= self.annotations.len() {
            return;
        }
        self.annotations[index].text.pop();
        self.update_ime();
        self.window.request_redraw();
    }

    pub fn on_ime(&mut self, event: &Ime) {
        if self.editing_text.is_none() {
            return;
        }
        match event {
            Ime::Preedit(text, _) => self.preedit = text.clone(),
            Ime::Commit(text) => self.append_text(text, true),
            Ime::Enabled | Ime::Disabled => {}
        }
        self.window.request_redraw();
    }

    /// 进入编辑时开启输入法，并把候选窗定位到文字光标处。
    fn update_ime(&mut self) {
        let editing = self.editing_text.is_some();
        self.window.set_ime_allowed(editing);
        if !editing {
            return;
        }

        let Some(index) = self.editing_text else {
            return;
        };
        if index >= self.annotations.len() {
            return;
        }
        let (text, font_size, origin) = {
            let annotation = &self.annotations[index];
            (
                annotation.text.clone(),
                annotation.font_size,
                annotation.points[0],
            )
        };
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }

        let lines = text.split('\n').count().max(1) as f64;
        let line_height = self
            .cache
            .mask(&text, font_size)
            .map(|mask| mask.height as f64 / lines)
            .unwrap_or(font_size as f64);
        let last_width = self
            .cache
            .mask(text.split('\n').last().unwrap_or(""), font_size)
            .map(|mask| mask.width as f64)
            .unwrap_or(0.0);

        let x = (origin.0 + last_width) * size.width as f64 / self.width as f64;
        let y = (origin.1 + (lines - 1.0) * line_height) * size.height as f64 / self.height as f64;
        self.window.set_ime_cursor_area(
            PhysicalPosition::new(x.round() as i32, y.round() as i32),
            PhysicalSize::new(1, font_size.max(1) as u32),
        );
    }

    fn build_image(&mut self, selection: Rect) -> Option<RgbaImage> {
        // 编辑中的文字先提交，预编辑串和光标等辅助元素不参与导出
        self.finalize_text_edit();
        if let Some(current) = self.current.take()
            && current.is_meaningful()
        {
            self.annotations.push(current);
        }
        render_output(
            &self.orig,
            self.width,
            self.height,
            selection,
            &self.annotations,
            &mut self.cache,
        )
    }

    fn finish(&mut self, selection: Rect) -> Signal {
        match self.build_image(selection) {
            Some(image) => Signal::Done(image),
            None => Signal::Cancel,
        }
    }

    fn request_save(&mut self, selection: Rect) -> Signal {
        match self.build_image(selection) {
            Some(image) => Signal::SaveRequest(image),
            None => Signal::Cancel,
        }
    }

    pub fn redraw(&mut self) {
        let size = self.window.inner_size();
        let (ww, wh) = (size.width, size.height);
        if ww == 0 || wh == 0 {
            return;
        }

        let total = ww as usize * wh as usize;
        if self.pixels.len() != total {
            self.pixels.resize(total, 0);
        }

        let selection_image = self.current_selection();
        let base = if selection_image.is_some() {
            &self.dim
        } else {
            &self.orig
        };
        copy_scaled(&mut self.pixels, base, self.width, self.height, ww, wh);

        let selection_window = selection_image.map(|rect| self.image_rect_to_window(rect));
        if let Some(selection_window) = selection_window {
            copy_region(
                &mut self.pixels,
                &self.orig,
                self.width,
                self.height,
                selection_window,
                ww,
                wh,
            );
        }

        if matches!(self.phase, Phase::Idle) {
            let mut canvas = Canvas::new(&mut self.pixels, ww, wh);
            paint_crosshair(&mut canvas, ww, wh, self.cursor);
        }

        if matches!(self.phase, Phase::Editing { .. }) {
            let view = View::new(
                ww as f64 / self.width as f64,
                wh as f64 / self.height as f64,
                0.0,
                0.0,
            );
            let mut canvas = Canvas::new(&mut self.pixels, ww, wh);
            canvas.set_clip(selection_window);
            annotate::draw_annotations(
                &mut canvas,
                &self.orig,
                self.width,
                self.height,
                &self.annotations,
                self.current.as_ref(),
                view,
                &mut self.cache,
            );

            // 文字编辑反馈：编辑框、预编辑文本和光标，只在窗口显示，不进入导出
            if let Some(index) = self.editing_text
                && let Some(annotation) = self.annotations.get(index).cloned()
            {
                let pixel_size = (annotation.font_size as f64 * view.scale())
                    .round()
                    .max(1.0) as i32;
                let origin = view.point(annotation.points[0]);
                let lines: Vec<&str> = annotation.text.split('\n').collect();
                let count = lines.len().max(1) as f64;

                let block = self
                    .cache
                    .mask(&annotation.text, pixel_size)
                    .map(|mask| (mask.width as f64, mask.height as f64));
                let (block_width, block_height) = block.unwrap_or((0.0, pixel_size as f64));
                let line_height = (block_height / count).max(1.0);
                let last_line = lines.last().copied().unwrap_or("");
                let last_width = self
                    .cache
                    .mask(last_line, pixel_size)
                    .map(|mask| mask.width as f64)
                    .unwrap_or(0.0);

                let caret_top = origin.1 + (count - 1.0) * line_height;
                let caret_x = origin.0 + last_width;

                canvas.stroke_round_rect(
                    Rect::from_points(
                        origin,
                        (origin.0 + block_width.max(8.0), origin.1 + line_height.max(8.0)),
                    ),
                    3.0 * self.ui,
                    1.5 * self.ui,
                    ACCENT,
                );

                if self.preedit.is_empty() {
                    canvas.line(
                        (caret_x, caret_top),
                        (caret_x, caret_top + line_height),
                        1.5 * self.ui,
                        ACCENT,
                    );
                } else {
                    let preedit_width = self
                        .cache
                        .mask(&self.preedit, pixel_size)
                        .map(|mask| mask.width as f64);
                    if let Some(mask) = self.cache.mask(&self.preedit, pixel_size) {
                        mask.draw(&mut canvas, (caret_x, caret_top), annotation.color);
                    }
                    if let Some(width) = preedit_width {
                        canvas.line(
                            (caret_x + width, caret_top),
                            (caret_x + width, caret_top + line_height),
                            1.5 * self.ui,
                            ACCENT,
                        );
                    }
                }
            } else if let Some(index) = self.selected_text
                && let Some(annotation) = self.annotations.get(index).cloned()
            {
                let pixel_size = (annotation.font_size as f64 * view.scale())
                    .round()
                    .max(1.0) as i32;
                let size = self
                    .cache
                    .mask(&annotation.text, pixel_size)
                    .map(|mask| (mask.width as f64, mask.height as f64));
                if let Some((width, height)) = size {
                    let origin = view.point(annotation.points[0]);
                    canvas.stroke_round_rect(
                        Rect::from_points(origin, (origin.0 + width, origin.1 + height)),
                        3.0 * self.ui,
                        1.5 * self.ui,
                        ACCENT,
                    );
                }
            }
        }

        if let Some(selection_window) = selection_window {
            let mut canvas = Canvas::new(&mut self.pixels, ww, wh);
            paint_selection_border(&mut canvas, selection_window, self.ui);
        }

        if let Some(selection_window) = selection_window
            && matches!(self.phase, Phase::Editing { .. })
        {
            let bar = toolbar::layout(selection_window, ww, wh, self.ui);
            let mut canvas = Canvas::new(&mut self.pixels, ww, wh);
            toolbar::paint(
                &mut canvas,
                &bar,
                self.tool,
                self.hover,
                !self.annotations.is_empty(),
                self.color,
                self.font_size,
                &mut self.cache,
                self.ui,
            );
        }

        // 顶部小提示：白底胶囊 + 单行文字，不参与导出
        if !self.toast.is_empty()
            && let Some(mask) = self
                .cache
                .mask(&self.toast, (13.0 * self.ui).round().max(1.0) as i32)
        {
            let pad = (10.0 * self.ui).round() as i64;
            let pill_width = mask.width as i64 + pad * 2;
            let pill_height = mask.height as i64 + pad * 2;
            let x = ((ww as i64 - pill_width) / 2).clamp((8.0 * self.ui) as i64, ww as i64 - pill_width - (8.0 * self.ui) as i64);
            let y = (14.0 * self.ui) as i64;
            let pill = Rect::new(x, y, x + pill_width, y + pill_height);

            let mut canvas = Canvas::new(&mut self.pixels, ww, wh);
            canvas.fill_round_rect(pill.expand(1), 7.0 * self.ui, TOAST_BORDER);
            canvas.fill_round_rect(pill, 6.0 * self.ui, TOAST_BG);
            mask.draw(&mut canvas, (x as f64 + pad as f64, y as f64 + pad as f64), TOAST_TEXT);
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

    fn current_selection(&self) -> Option<Rect> {
        match self.phase {
            Phase::Idle => None,
            Phase::Selecting { anchor } => {
                let point = self.window_to_image(self.cursor.0, self.cursor.1);
                Some(Rect::from_points(anchor, point).clamp_to(self.width, self.height))
                    .filter(|rect| !rect.is_empty())
            }
            Phase::Editing { selection } => Some(selection),
        }
    }

    fn toolbar(&self) -> Option<Toolbar> {
        let Phase::Editing { selection } = self.phase else {
            return None;
        };
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return None;
        }
        let selection_window = self.image_rect_to_window(selection);
        Some(toolbar::layout(
            selection_window,
            size.width,
            size.height,
            self.ui,
        ))
    }

    fn window_to_image(&self, x: f64, y: f64) -> Point {
        let size = self.window.inner_size();
        (
            x * self.width as f64 / size.width as f64,
            y * self.height as f64 / size.height as f64,
        )
    }

    fn image_rect_to_window(&self, rect: Rect) -> Rect {
        let size = self.window.inner_size();
        let scale_x = size.width as f64 / self.width as f64;
        let scale_y = size.height as f64 / self.height as f64;
        Rect {
            x0: (rect.x0 as f64 * scale_x).floor() as i64,
            y0: (rect.y0 as f64 * scale_y).floor() as i64,
            x1: (rect.x1 as f64 * scale_x).ceil() as i64,
            y1: (rect.y1 as f64 * scale_y).ceil() as i64,
        }
    }
}

fn current_cursor_position() -> Option<(f64, f64)> {
    let mut point = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut point) } == 0 {
        return None;
    }
    Some((point.x as f64, point.y as f64))
}

fn dim_color(color: u32) -> u32 {
    let r = ((color >> 16) & 0xff) * 2 / 5;
    let g = ((color >> 8) & 0xff) * 2 / 5;
    let b = (color & 0xff) * 2 / 5;
    (r << 16) | (g << 8) | b
}

fn copy_scaled(pixels: &mut [u32], source: &[u32], sw: u32, sh: u32, ww: u32, wh: u32) {
    if sw == ww && sh == wh {
        pixels.copy_from_slice(source);
        return;
    }
    for y in 0..wh {
        let iy = (y as u64 * sh as u64 / wh as u64) as u32;
        let source_row = (iy * sw) as usize;
        let destination_row = y as usize * ww as usize;
        for x in 0..ww {
            let ix = (x as u64 * sw as u64 / ww as u64) as u32;
            pixels[destination_row + x as usize] = source[source_row + ix as usize];
        }
    }
}

fn copy_region(
    pixels: &mut [u32],
    source: &[u32],
    sw: u32,
    sh: u32,
    target: Rect,
    ww: u32,
    wh: u32,
) {
    let area = target.clamp_to(ww, wh);
    if area.is_empty() {
        return;
    }

    if sw == ww && sh == wh {
        for y in area.y0..area.y1 {
            let row = y as usize * sw as usize;
            pixels[row + area.x0 as usize..row + area.x1 as usize]
                .copy_from_slice(&source[row + area.x0 as usize..row + area.x1 as usize]);
        }
    } else {
        for y in area.y0..area.y1 {
            let iy = (y as u64 * sh as u64 / wh as u64) as u32;
            let source_row = (iy * sw) as usize;
            let destination_row = y as usize * ww as usize;
            for x in area.x0..area.x1 {
                let ix = (x as u64 * sw as u64 / ww as u64) as u32;
                pixels[destination_row + x as usize] = source[source_row + ix as usize];
            }
        }
    }
}

fn paint_crosshair(canvas: &mut Canvas, width: u32, height: u32, cursor: (f64, f64)) {
    if cursor.0 < 0.0 || cursor.1 < 0.0 {
        return;
    }
    let cx = cursor.0.round() as i64;
    let cy = cursor.1.round() as i64;
    if cx < 0 || cy < 0 || cx >= width as i64 || cy >= height as i64 {
        return;
    }
    for x in 0..width as i64 {
        canvas.blend(x, cy, 0x00FFFFFF, 96);
    }
    for y in 0..height as i64 {
        canvas.blend(cx, y, 0x00FFFFFF, 96);
    }
}

fn paint_selection_border(canvas: &mut Canvas, selection: Rect, ui: f64) {
    let thickness = (2.0 * ui).round().max(1.0) as i64;
    let Rect { x0, y0, x1, y1 } = selection;
    canvas.fill_rect(
        Rect::new(x0 - thickness, y0 - thickness, x0, y1 + thickness),
        ACCENT,
    );
    canvas.fill_rect(
        Rect::new(x1, y0 - thickness, x1 + thickness, y1 + thickness),
        ACCENT,
    );
    canvas.fill_rect(Rect::new(x0, y0 - thickness, x1, y0), ACCENT);
    canvas.fill_rect(Rect::new(x0, y1, x1, y1 + thickness), ACCENT);
}

fn render_output(
    orig: &[u32],
    width: u32,
    height: u32,
    selection: Rect,
    annotations: &[Annotation],
    cache: &mut TextCache,
) -> Option<RgbaImage> {
    let selection = selection.clamp_to(width, height);
    if selection.width() < 1 || selection.height() < 1 {
        return None;
    }

    let output_width = selection.width() as u32;
    let output_height = selection.height() as u32;
    let mut buffer = Vec::with_capacity((output_width * output_height) as usize);
    for y in selection.y0..selection.y1 {
        let row = y as usize * width as usize;
        buffer.extend_from_slice(&orig[row + selection.x0 as usize..row + selection.x1 as usize]);
    }

    {
        let view = View::new(1.0, 1.0, -(selection.x0 as f64), -(selection.y0 as f64));
        let mut canvas = Canvas::new(&mut buffer, output_width, output_height);
        annotate::draw_annotations(&mut canvas, orig, width, height, annotations, None, view, cache);
    }

    let mut rgba = Vec::with_capacity((output_width * output_height * 4) as usize);
    for color in buffer {
        rgba.extend_from_slice(&[
            ((color >> 16) & 0xff) as u8,
            ((color >> 8) & 0xff) as u8,
            (color & 0xff) as u8,
            255,
        ]);
    }
    RgbaImage::from_raw(output_width, output_height, rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(width: u32, height: u32) -> Vec<u32> {
        (0..height)
            .flat_map(|y| (0..width).map(move |x| (x << 16) | (y << 8) | 0x30))
            .collect()
    }

    #[test]
    fn render_output_crops_and_keeps_annotations() {
        let (width, height) = (200u32, 160u32);
        let orig = gradient(width, height);
        let mut cache = TextCache::new();
        let mut annotation = Annotation::new(Tool::Rect, (20.0, 20.0), 1.0);
        annotation.update_end((80.0, 60.0));

        let image = render_output(
            &orig,
            width,
            height,
            Rect::new(10, 10, 110, 90),
            &[annotation],
            &mut cache,
        )
        .expect("应当生成截图");

        assert_eq!((image.width(), image.height()), (100, 80));
        // 选区左上角对应原图 (10,10)
        assert_eq!(image.get_pixel(0, 0).0, [10, 10, 0x30, 255]);
        // 矩形标注的上边缘 (原图 y=20 -> 输出 y=10)
        assert_eq!(image.get_pixel(20, 10).0, [0xE5, 0x48, 0x4D, 255]);
        // 框内保持原图
        assert_eq!(image.get_pixel(20, 30).0, [30, 40, 0x30, 255]);
    }

    #[test]
    fn render_output_includes_text_annotations() {
        let (width, height) = (120u32, 120u32);
        let orig = gradient(width, height);
        let mut cache = TextCache::new();

        let mut annotation = Annotation::new(Tool::Text, (20.0, 30.0), 1.0);
        annotation.text = "文字".to_string();
        annotation.font_size = 24;
        annotation.color = 0x003B82F6;

        let image = render_output(&orig, width, height, Rect::new(0, 0, 120, 120), &[annotation], &mut cache)
            .expect("应当生成截图");

        let painted = image
            .as_raw()
            .chunks_exact(4)
            .filter(|pixel| *pixel == [0x3B, 0x82, 0xF6, 255])
            .count();
        assert!(painted > 0, "导出图应当包含文字");
    }

    #[test]
    fn empty_selection_is_cancelled() {
        let orig = gradient(100, 100);
        let mut cache = TextCache::new();
        assert!(
            render_output(&orig, 100, 100, Rect::new(5, 5, 5, 40), &[], &mut cache).is_none()
        );
    }

    #[test]
    fn copy_scaled_matches_when_sizes_equal() {
        let source = gradient(10, 10);
        let mut pixels = vec![0; 100];
        copy_scaled(&mut pixels, &source, 10, 10, 10, 10);
        assert_eq!(pixels, source);
    }

    /// 手动运行：cargo test preview_editor -- --ignored --nocapture，生成工具栏与标注预览图。
    #[test]
    #[ignore = "生成编辑界面预览图"]
    fn preview_editor() {
        use crate::toolbar::{self, Button};

        let (width, height) = (900u32, 620u32);
        let mut source = vec![0u32; (width * height) as usize];
        for y in 0..height {
            for x in 0..width {
                let checker = if ((x / 6) + (y / 6)) % 2 == 0 { 45 } else { 0 };
                let r = x * 160 / width + checker + 20;
                let g = y * 160 / height + checker + 30;
                let b = 110 + ((x / 40 + y / 40) % 2) * 40;
                source[(y * width + x) as usize] = (r << 16) | (g << 8) | b;
            }
        }
        let mut pixels = source.clone();
        let selection = Rect::new(80, 100, 820, 470);

        let mut rectangle = Annotation::new(Tool::Rect, (140.0, 150.0), 1.5);
        rectangle.update_end((360.0, 280.0));
        let mut ellipse = Annotation::new(Tool::Ellipse, (420.0, 150.0), 1.5);
        ellipse.update_end((700.0, 280.0));
        let mut arrow = Annotation::new(Tool::Arrow, (160.0, 360.0), 1.5);
        arrow.update_end((400.0, 320.0));
        let mut pen = Annotation::new(Tool::Pen, (450.0, 360.0), 1.5);
        for step in 1..=12 {
            let x = 450.0 + step as f64 * 16.0;
            let y = 380.0 + (step as f64 * 0.8).sin() * 26.0;
            pen.push_point((x, y), 1.0);
        }
        let mut mosaic = Annotation::new(Tool::Mosaic, (600.0, 410.0), 1.5);
        for step in 1..=6 {
            mosaic.push_point((600.0 + step as f64 * 20.0, 410.0), 1.0);
        }
        // 演示调色板：矩形用默认红色，其余用不同颜色
        ellipse.color = annotate::COLORS[2];
        arrow.color = annotate::COLORS[1];
        pen.color = annotate::COLORS[5];
        let mut label = Annotation::new(Tool::Text, (150.0, 420.0), 1.5);
        label.text = "文字标注".to_string();
        label.font_size = 32;
        label.color = annotate::COLORS[3];
        let mut cache = TextCache::new();

        {
            let mut canvas = Canvas::new(&mut pixels, width, height);
            canvas.set_clip(Some(selection));
            annotate::draw_annotations(
                &mut canvas,
                &source,
                width,
                height,
                &[rectangle, ellipse, arrow, pen, mosaic, label],
                None,
                View::identity(),
                &mut cache,
            );
        }
        {
            let mut canvas = Canvas::new(&mut pixels, width, height);
            paint_selection_border(&mut canvas, selection, 1.5);
        }
        {
            let bar = toolbar::layout(selection, width, height, 1.5);
            let mut canvas = Canvas::new(&mut pixels, width, height);
            toolbar::paint(
                &mut canvas,
                &bar,
                Some(Tool::Text),
                Some(Button::FontLarger),
                true,
                annotate::COLORS[0],
                32,
                &mut cache,
                1.5,
            );
        }

        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for color in &pixels {
            rgba.extend_from_slice(&[
                ((color >> 16) & 0xff) as u8,
                ((color >> 8) & 0xff) as u8,
                (color & 0xff) as u8,
                255,
            ]);
        }
        let image = RgbaImage::from_raw(width, height, rgba).expect("预览尺寸匹配");
        let path = std::env::temp_dir().join("toolbox_editor_preview.png");
        image.save(&path).expect("保存预览");
        println!("preview: {}", path.display());
    }
}
