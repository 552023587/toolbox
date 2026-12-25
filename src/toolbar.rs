use crate::annotate::{self, Tool};
use crate::canvas::{ACCENT, Canvas, Point, Rect};
use crate::i18n::{self, Key};
use crate::text::TextCache;

const PANEL: u32 = 0x00F7F8FA;
const PANEL_BORDER: u32 = 0x00D2D8E2;
const ICON: u32 = 0x002F3540;
const HOVER: u32 = 0x00E7ECF4;
const DISABLED: u32 = 0x00AEB5C1;
const SEPARATOR: u32 = 0x00DEE3EB;
const WHITE: u32 = 0x00FFFFFF;

const BUTTONS: [Button; 19] = [
    Button::Tool(Tool::Rect),
    Button::Tool(Tool::Ellipse),
    Button::Tool(Tool::Arrow),
    Button::Tool(Tool::Pen),
    Button::Tool(Tool::Mosaic),
    Button::Tool(Tool::Text),
    Button::Color(annotate::COLORS[0]),
    Button::Color(annotate::COLORS[1]),
    Button::Color(annotate::COLORS[2]),
    Button::Color(annotate::COLORS[3]),
    Button::Color(annotate::COLORS[4]),
    Button::Color(annotate::COLORS[5]),
    Button::FontSmaller,
    Button::FontLarger,
    Button::Undo,
    Button::Ocr,
    Button::Save,
    Button::Done,
    Button::Cancel,
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Tool(Tool),
    Color(u32),
    FontSmaller,
    FontLarger,
    Undo,
    Ocr,
    Save,
    Done,
    Cancel,
}

#[derive(Clone, Debug)]
pub struct Slot {
    pub rect: Rect,
    pub button: Button,
}

#[derive(Clone, Debug)]
pub struct Toolbar {
    pub rect: Rect,
    pub slots: Vec<Slot>,
    /// 字号数字的显示区域（在 A- 与 A+ 之间），不是可点击按钮。
    pub size_label: Rect,
    /// 分组分隔符（整条矩形，换行时属于各自所在行）。
    separators: Vec<Rect>,
}

/// 单行放不下时拆成两行（工具+颜色 / 字号+动作），并始终限制在屏幕内。
pub fn layout(selection: Rect, screen_width: u32, screen_height: u32, ui: f64) -> Toolbar {
    let button = 34.0 * ui;
    let gap = 3.0 * ui;
    let separator = 9.0 * ui;
    let padding = 6.0 * ui;
    let label = 26.0 * ui;
    let margin = 10.0 * ui;
    let offset = 9.0 * ui;

    // 分隔符位于这些按钮之后：工具组、颜色组、字号组
    let group_ends: [usize; 3] = [5, 11, 13];
    let has_label = |start: usize, end: usize| start <= 12 && end >= 13;
    let row_width = |start: usize, end: usize| {
        let count = (end - start) as f64;
        let mut width = padding * 2.0 + button * count + gap * (count - 1.0);
        for &index in &group_ends {
            if index >= start && index < end {
                width += separator;
            }
        }
        if has_label(start, end) {
            width += label + gap;
        }
        width
    };

    let single = row_width(0, BUTTONS.len());
    let wrap = single + margin * 2.0 > screen_width as f64;
    let rows: [(usize, usize); 2] = if wrap {
        [(0, 12), (12, BUTTONS.len())]
    } else {
        [(0, BUTTONS.len()), (0, 0)]
    };
    let row_count = usize::from(wrap) + 1;
    let height = row_count as f64 * (button + padding * 2.0) + (row_count - 1) as f64 * gap;

    let mut y = selection.y1 as f64 + offset;
    if y + height > screen_height as f64 - margin {
        y = selection.y0 as f64 - offset - height;
    }
    let max_y = (screen_height as f64 - height - margin).max(margin);
    y = y.clamp(margin, max_y);

    let center_x = (selection.x0 + selection.x1) as f64 / 2.0;
    let mut slots = Vec::with_capacity(BUTTONS.len());
    let mut separators = Vec::new();
    let mut size_label = Rect::new(0, 0, 0, 0);
    let separator_width = (1.0 * ui).round().max(1.0) as i64;
    let mut row_rects = Vec::new();

    for (row, &(start, end)) in rows.iter().enumerate() {
        if end <= start {
            continue;
        }
        let row_height = button + padding * 2.0;
        let width = row_width(start, end);
        let max_x = (screen_width as f64 - width - margin).max(margin);
        let x = (center_x - width / 2.0).clamp(margin, max_x);
        let row_top = y + row as f64 * (row_height + gap);
        row_rects.push(Rect::new(
            x.round() as i64,
            row_top.round() as i64,
            (x + width).round() as i64,
            (row_top + row_height).round() as i64,
        ));

        let mut cursor_x = x + padding;
        let top = row_top + padding;
        for index in start..end {
            let kind = BUTTONS[index];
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

            // 字号数字夹在 A- 与 A+ 之间
            if kind == Button::FontSmaller {
                size_label = Rect::new(
                    cursor_x.round() as i64,
                    top.round() as i64,
                    (cursor_x + label).round() as i64,
                    (top + button).round() as i64,
                );
                cursor_x += label + gap;
            }

            if group_ends.contains(&index) {
                separators.push(Rect::new(
                    (cursor_x + separator / 2.0).round() as i64,
                    top.round() as i64,
                    ((cursor_x + separator / 2.0).round() as i64) + separator_width,
                    (top + button).round() as i64,
                ));
                cursor_x += separator;
            }
        }
    }

    let bounds = row_rects
        .first()
        .map(|first| {
            row_rects.iter().skip(1).fold(*first, |acc, rect| Rect {
                x0: acc.x0.min(rect.x0),
                y0: acc.y0.min(rect.y0),
                x1: acc.x1.max(rect.x1),
                y1: acc.y1.max(rect.y1),
            })
        })
        .unwrap_or(Rect::new(0, 0, 0, 0));

    Toolbar {
        rect: bounds,
        slots,
        size_label,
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

pub fn paint(
    canvas: &mut Canvas,
    toolbar: &Toolbar,
    active: Option<Tool>,
    hover: Option<Button>,
    undo_enabled: bool,
    selected_color: u32,
    font_size: i32,
    cache: &mut TextCache,
    ui: f64,
) {
    canvas.fill_round_rect(toolbar.rect.expand(1), 8.0 * ui, PANEL_BORDER);
    canvas.fill_round_rect(toolbar.rect, 7.0 * ui, PANEL);

    for slot in &toolbar.slots {
        let active_tool = matches!(slot.button, Button::Tool(tool) if Some(tool) == active);
        let primary = slot.button == Button::Done;
        let disabled = slot.button == Button::Undo && !undo_enabled;
        let hovered = hover == Some(slot.button) && !disabled;

        if active_tool || primary {
            canvas.fill_round_rect(slot.rect, 6.0 * ui, ACCENT);
        } else if hovered {
            canvas.fill_round_rect(slot.rect, 6.0 * ui, HOVER);
        }

        let color = if active_tool || primary {
            WHITE
        } else if disabled {
            DISABLED
        } else {
            ICON
        };
        paint_icon(canvas, slot.button, slot.rect, color, selected_color, ui, cache);
    }

    // 当前字号
    if !toolbar.size_label.is_empty()
        && let Some(mask) = cache.mask(&font_size.to_string(), (11.0 * ui).round().max(1.0) as i32)
    {
        let origin = (
            (toolbar.size_label.x0 + toolbar.size_label.x1) as f64 / 2.0 - mask.width as f64 / 2.0,
            (toolbar.size_label.y0 + toolbar.size_label.y1) as f64 / 2.0 - mask.height as f64 / 2.0,
        );
        mask.draw(canvas, origin, ICON);
    }

    for &rect in &toolbar.separators {
        canvas.fill_rect(rect, SEPARATOR);
    }
}

fn paint_icon(
    canvas: &mut Canvas,
    button: Button,
    rect: Rect,
    color: u32,
    selected_color: u32,
    ui: f64,
    cache: &mut TextCache,
) {
    let cx = (rect.x0 + rect.x1) as f64 / 2.0;
    let cy = (rect.y0 + rect.y1) as f64 / 2.0;
    let stroke = 2.0 * ui;

    match button {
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
        Button::Tool(Tool::Pen) => {
            canvas.line(
                (cx - 6.5 * ui, cy + 6.5 * ui),
                (cx + 5.5 * ui, cy - 5.5 * ui),
                2.2 * ui,
                color,
            );
            canvas.circle_filled((cx - 6.5 * ui, cy + 6.5 * ui), 1.7 * ui, color);
        }
        Button::Tool(Tool::Mosaic) => {
            let cell = 5.0 * ui;
            let gap = 1.8 * ui;
            let origin = (cx - cell - gap / 2.0, cy - cell - gap / 2.0);
            for (i, j) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let x = origin.0 + i as f64 * (cell + gap);
                let y = origin.1 + j as f64 * (cell + gap);
                let square = Rect::new(
                    x.round() as i64,
                    y.round() as i64,
                    (x + cell).round() as i64,
                    (y + cell).round() as i64,
                );
                if (i + j) % 2 == 0 {
                    canvas.fill_rect(square, color);
                } else {
                    canvas.stroke_round_rect(square, 0.8 * ui, 1.2 * ui, color);
                }
            }
        }
        Button::Tool(Tool::Text) => {
            canvas.line(
                (cx - 6.5 * ui, cy - 6.0 * ui),
                (cx + 6.5 * ui, cy - 6.0 * ui),
                stroke,
                color,
            );
            canvas.line((cx, cy - 6.0 * ui), (cx, cy + 6.5 * ui), stroke, color);
        }
        Button::FontSmaller => paint_font_button(canvas, rect, color, ui, false),
        Button::FontLarger => paint_font_button(canvas, rect, color, ui, true),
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
        Button::Save => paint_save(canvas, cx, cy, ui, color),
        Button::Ocr => {
            // “文”字形作为文字识别图标（英文界面用 T）
            if let Some(mask) = cache.mask(i18n::t(Key::GlyphOcr), (13.0 * ui).round().max(1.0) as i32) {
                let origin = (
                    cx - mask.width as f64 / 2.0,
                    cy - mask.height as f64 / 2.0,
                );
                mask.draw(canvas, origin, color);
            }
        }
        Button::Done => {
            let width = 2.6 * ui;
            canvas.line(
                (cx - 6.5 * ui, cy + 0.5 * ui),
                (cx - 2.0 * ui, cy + 5.0 * ui),
                width,
                color,
            );
            canvas.line(
                (cx - 2.0 * ui, cy + 5.0 * ui),
                (cx + 7.0 * ui, cy - 5.5 * ui),
                width,
                color,
            );
        }
        Button::Cancel => {
            canvas.line(
                (cx - 5.5 * ui, cy - 5.5 * ui),
                (cx + 5.5 * ui, cy + 5.5 * ui),
                2.2 * ui,
                color,
            );
            canvas.line(
                (cx + 5.5 * ui, cy - 5.5 * ui),
                (cx - 5.5 * ui, cy + 5.5 * ui),
                2.2 * ui,
                color,
            );
        }
    }
}

fn paint_font_button(canvas: &mut Canvas, rect: Rect, color: u32, ui: f64, grow: bool) {
    let cx = (rect.x0 + rect.x1) as f64 / 2.0;
    let cy = (rect.y0 + rect.y1) as f64 / 2.0;
    let stroke = 1.8 * ui;
    let height = (if grow { 12.0 } else { 9.0 }) * ui;
    let apex = (cx - 4.0 * ui, cy - height / 2.0);

    // A 字形：两条斜边加横杠
    canvas.line((apex.0 - height * 0.24, cy + height / 2.0), apex, stroke, color);
    canvas.line(apex, (apex.0 + height * 0.24, cy + height / 2.0), stroke, color);
    canvas.line(
        (apex.0 - height * 0.14, cy + height * 0.16),
        (apex.0 + height * 0.14, cy + height * 0.16),
        stroke,
        color,
    );

    // 右侧的 +/-
    let sign_x = cx + 5.0 * ui;
    canvas.line((sign_x - 2.4 * ui, cy), (sign_x + 2.4 * ui, cy), stroke, color);
    if grow {
        canvas.line((sign_x, cy - 2.4 * ui), (sign_x, cy + 2.4 * ui), stroke, color);
    }
}

fn paint_undo(canvas: &mut Canvas, cx: f64, cy: f64, ui: f64, color: u32) {
    let stroke = 2.0 * ui;
    let mid_y = cy - 2.0 * ui;
    let head_x = cx - 7.0 * ui;

    // 左箭头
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
    // 横线
    canvas.line(
        (cx - 2.0 * ui, mid_y),
        (cx + 3.0 * ui, mid_y),
        stroke,
        color,
    );

    // 向右下方弯回的尾巴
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
    fn toolbar_goes_below_selection_when_space_allows() {
        let selection = Rect::new(200, 100, 600, 300);
        let toolbar = layout(selection, 1920, 1080, 1.0);
        assert!(toolbar.rect.y0 > selection.y1);
        assert!(toolbar.rect.x0 >= 10);
    }

    #[test]
    fn toolbar_moves_above_selection_near_bottom() {
        let selection = Rect::new(200, 900, 600, 1040);
        let toolbar = layout(selection, 1920, 1080, 1.0);
        assert!(toolbar.rect.y1 < selection.y0);
    }

    #[test]
    fn toolbar_stays_inside_screen() {
        for selection in [
            Rect::new(0, 0, 1920, 1080),
            Rect::new(0, 0, 100, 50),
            Rect::new(1850, 1000, 1920, 1080),
        ] {
            let toolbar = layout(selection, 1920, 1080, 1.5);
            assert!(toolbar.rect.x0 >= 0);
            assert!(toolbar.rect.y0 >= 0);
            assert!(toolbar.rect.x1 <= 1920);
            assert!(toolbar.rect.y1 <= 1080);
        }
    }

    #[test]
    fn toolbar_wraps_to_two_rows_on_a_narrow_screen() {
        let toolbar = layout(Rect::new(100, 100, 500, 400), 700, 600, 1.0);
        assert_eq!(toolbar.slots.len(), BUTTONS.len());
        assert!(toolbar.rect.x0 >= 0 && toolbar.rect.x1 <= 700);
        assert!(toolbar.rect.y0 >= 0 && toolbar.rect.y1 <= 600);

        let first = &toolbar.slots[0];
        let font = toolbar
            .slots
            .iter()
            .find(|slot| slot.button == Button::FontSmaller)
            .expect("应当有字号按钮");
        let undo = toolbar
            .slots
            .iter()
            .find(|slot| slot.button == Button::Undo)
            .expect("应当有撤销按钮");

        // 窄屏下字号组与动作组在第二行
        assert!(font.rect.y0 > first.rect.y1);
        assert_eq!(font.rect.y0, undo.rect.y0);
        assert!(toolbar.size_label.x0 >= font.rect.x1);
    }

    #[test]
    fn ocr_button_is_in_the_action_group() {
        let toolbar = layout(Rect::new(100, 100, 700, 500), 1920, 1080, 1.5);
        let undo = toolbar
            .slots
            .iter()
            .find(|slot| slot.button == Button::Undo)
            .expect("应当有撤销按钮");
        let ocr = toolbar
            .slots
            .iter()
            .find(|slot| slot.button == Button::Ocr)
            .expect("应当有文字识别按钮");
        let save = toolbar
            .slots
            .iter()
            .find(|slot| slot.button == Button::Save)
            .expect("应当有保存按钮");

        assert!(ocr.rect.x0 > undo.rect.x1 && ocr.rect.x1 < save.rect.x0);
        assert_eq!(ocr.rect.y0, undo.rect.y0);
    }

    #[test]
    fn hit_test_finds_button_centers() {
        let toolbar = layout(Rect::new(100, 100, 700, 500), 1920, 1080, 1.5);
        let first = &toolbar.slots[0];
        let center = (
            (first.rect.x0 + first.rect.x1) as f64 / 2.0,
            (first.rect.y0 + first.rect.y1) as f64 / 2.0,
        );
        assert_eq!(button_at(&toolbar, center), Some(Button::Tool(Tool::Rect)));
        assert_eq!(button_at(&toolbar, (5.0, 5.0)), None);
    }

    #[test]
    fn hit_test_finds_color_button_centers() {
        let toolbar = layout(Rect::new(100, 100, 700, 500), 1920, 1080, 1.5);
        assert_eq!(toolbar.slots.len(), BUTTONS.len());
        assert_eq!(toolbar.separators.len(), 3);

        let slot = &toolbar.slots[8];
        assert_eq!(slot.button, Button::Color(annotate::COLORS[2]));
        let center = (
            (slot.rect.x0 + slot.rect.x1) as f64 / 2.0,
            (slot.rect.y0 + slot.rect.y1) as f64 / 2.0,
        );
        assert_eq!(
            button_at(&toolbar, center),
            Some(Button::Color(annotate::COLORS[2]))
        );
    }

    #[test]
    fn text_tool_and_font_buttons_are_laid_out_in_order() {
        let toolbar = layout(Rect::new(100, 100, 700, 500), 1920, 1080, 1.5);
        let text = toolbar
            .slots
            .iter()
            .find(|slot| slot.button == Button::Tool(Tool::Text))
            .expect("工具组应当有文字按钮");
        let smaller = toolbar
            .slots
            .iter()
            .find(|slot| slot.button == Button::FontSmaller)
            .expect("应当有减小字号按钮");
        let larger = toolbar
            .slots
            .iter()
            .find(|slot| slot.button == Button::FontLarger)
            .expect("应当有增大字号按钮");

        assert_eq!(text.button, Button::Tool(Tool::Text));
        assert!(text.rect.x0 < smaller.rect.x0 && smaller.rect.x0 < larger.rect.x0);
        // 字号数字位于两个字号按钮之间
        assert!(toolbar.size_label.x0 >= smaller.rect.x1);
        assert!(toolbar.size_label.x1 <= larger.rect.x0);
    }
}
