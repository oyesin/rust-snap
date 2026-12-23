use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSColor, NSFont, NSFontAttributeName, NSForegroundColorAttributeName, NSStringDrawing,
};
use objc2_core_graphics::{CGContext, CGLineCap, CGLineJoin};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

use crate::{
    editor::{
        Editor, Tool,
        annotation::{Color, FontSize, LineWidth, MosaicSize},
    },
    geometry::{Point, Rect, Size},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Tool(Tool),
    Color(Color),
    Width(LineWidth),
    FontSize(FontSize),
    MosaicSize(MosaicSize),
    ConfirmText,
    CancelText,
    Undo,
    Redo,
    Cancel,
    Pin,
    Save,
    Copy,
}

impl Action {
    fn selected(self, editor: &Editor) -> bool {
        match self {
            Self::Tool(tool) => editor.tool() == Some(tool),
            Self::Color(color) => editor.style.color == color,
            Self::Width(width) => editor.style.width == width,
            Self::FontSize(size) => editor.font_size == size,
            Self::MosaicSize(size) => editor.mosaic_size == size,
            _ => false,
        }
    }
}

type Group = &'static [(Action, &'static str)];
const TOOLS: Group = &[
    (Action::Tool(Tool::Arrow), "箭头"),
    (Action::Tool(Tool::Rectangle), "矩形"),
    (Action::Tool(Tool::Ellipse), "椭圆"),
    (Action::Tool(Tool::Freehand), "画笔"),
    (Action::Tool(Tool::Text), "文字"),
    (Action::Tool(Tool::Mosaic), "马赛克"),
    (Action::Tool(Tool::Blackout), "遮盖"),
];
const COLORS: Group = &[
    (Action::Color(Color::Red), "红色"),
    (Action::Color(Color::Yellow), "黄色"),
    (Action::Color(Color::Green), "绿色"),
    (Action::Color(Color::Blue), "蓝色"),
    (Action::Color(Color::White), "白色"),
    (Action::Color(Color::Black), "黑色"),
];
const WIDTHS: Group = &[
    (Action::Width(LineWidth::Thin), "细"),
    (Action::Width(LineWidth::Medium), "中"),
    (Action::Width(LineWidth::Thick), "粗"),
];
const SIZES: Group = &[
    (Action::FontSize(FontSize::Small), "小"),
    (Action::FontSize(FontSize::Medium), "中"),
    (Action::FontSize(FontSize::Large), "大"),
];
const MOSAIC_SIZES: Group = &[
    (Action::MosaicSize(MosaicSize::Small), "小"),
    (Action::MosaicSize(MosaicSize::Medium), "中"),
    (Action::MosaicSize(MosaicSize::Large), "大"),
];
const HISTORY: Group = &[(Action::Undo, "撤销"), (Action::Redo, "重做")];
const FINISH: Group = &[
    (Action::Cancel, "取消"),
    (Action::Pin, "钉图"),
    (Action::Save, "保存"),
    (Action::Copy, "复制"),
];
const EDITING: &[Group] = &[
    COLORS,
    SIZES,
    &[(Action::CancelText, "取消"), (Action::ConfirmText, "确认")],
];
const DRAWING: &[Group] = &[TOOLS, COLORS, WIDTHS, HISTORY, FINISH];
const TEXT: &[Group] = &[TOOLS, COLORS, SIZES, HISTORY, FINISH];
const MOSAIC: &[Group] = &[TOOLS, MOSAIC_SIZES, HISTORY, FINISH];
const BLACKOUT: &[Group] = &[TOOLS, HISTORY, FINISH];
const BUTTON: f64 = 32.;
const GAP: f64 = 10.;

fn row_width(groups: &[Group]) -> f64 {
    groups.iter().map(|g| g.len()).sum::<usize>() as f64 * BUTTON
}

fn rows(mut groups: &'static [Group], limit: f64) -> impl Iterator<Item = &'static [Group]> {
    std::iter::from_fn(move || {
        let (first, rest) = groups.split_first()?;
        let mut width = row_width(std::slice::from_ref(first));
        let mut count = 1;
        for group in rest {
            width += row_width(std::slice::from_ref(group));
            if width > limit {
                break;
            }
            count += 1;
        }
        let (row, remaining) = groups.split_at(count);
        groups = remaining;
        Some(row)
    })
}

pub struct Button {
    pub action: Action,
    pub rect: Rect,
    title: &'static str,
    separator: bool,
}

#[derive(Clone, Copy)]
pub struct Toolbar {
    pub rect: Rect,
    groups: &'static [Group],
    row_limit: f64,
    screen: Size,
}

impl Toolbar {
    pub fn new(selection: Rect, screen: Size, editor: &Editor) -> Self {
        let groups = if editor.text_position().is_some() {
            EDITING
        } else {
            match editor.tool() {
                Some(Tool::Text) => TEXT,
                Some(Tool::Mosaic) => MOSAIC,
                Some(Tool::Blackout) => BLACKOUT,
                _ => DRAWING,
            }
        };
        // 组间换行。适度收紧按钮间距，给选区留出更多垂直空间。
        let row_limit = screen.width * 1.3;
        let (count, width) = rows(groups, row_limit)
            .map(row_width)
            .fold((0, 0.0_f64), |(count, max), width| {
                (count + 1, max.max(width))
            });
        let height = if count == 1 { 40. } else { 32. * count as f64 };
        let width = screen.width.min(width);
        let height = screen.height.min(height);
        let left = (selection.right - width).clamp(0., screen.width - width);
        let top = if selection.bottom + GAP + height <= screen.height {
            selection.bottom + GAP
        } else if selection.top >= GAP + height {
            selection.top - GAP - height
        } else {
            (selection.bottom - GAP - height).max(0.)
        };
        Self {
            rect: Rect {
                left,
                top,
                right: left + width,
                bottom: top + height,
            },
            groups,
            row_limit,
            screen,
        }
    }

    // 统一使用左上原点的逻辑坐标，绘制和命中测试共享分组、换行及缩放。
    pub fn buttons(self) -> Vec<Button> {
        let mut buttons = Vec::new();
        let r = self.rect;
        let height = (r.bottom - r.top) / rows(self.groups, self.row_limit).count() as f64;
        for (row, groups) in rows(self.groups, self.row_limit).enumerate() {
            let top = r.top + row as f64 * height;
            let width = row_width(groups);
            let span = width.min(r.right - r.left);
            let mut offset = 0.;
            let start = r.left + (r.right - r.left - span) / 2.;
            let mut left = start;
            for (group, &items) in groups.iter().enumerate() {
                for (index, &(action, title)) in items.iter().enumerate() {
                    offset += BUTTON;
                    let right = start + span * (offset / width);
                    buttons.push(Button {
                        action,
                        title,
                        separator: group > 0 && index == 0,
                        rect: Rect {
                            left,
                            top,
                            right,
                            bottom: top + height,
                        },
                    });
                    left = right;
                }
            }
        }
        buttons
    }

    pub fn hit(self, point: Point) -> Option<Action> {
        if !self.rect.contains(point) {
            return None;
        }
        self.buttons()
            .into_iter()
            .find(|b| b.rect.contains(point))
            .map(|b| b.action)
    }

    pub fn draw(
        self,
        cg: &CGContext,
        to_view: impl Fn(Rect) -> NSRect,
        editor: &Editor,
        pressed: Option<Action>,
        hovered: Option<Action>,
    ) {
        CGContext::set_rgb_fill_color(Some(cg), 0.09, 0.10, 0.13, 0.97);

        let font = NSFont::boldSystemFontOfSize(13.);
        let buttons = self.buttons();
        // 短行两侧保持透明，避免工具栏背景覆盖可操作的选区。
        for row in buttons.chunk_by(|a, b| a.rect.top == b.rect.top) {
            let mut area = row[0].rect;
            area.right = row[row.len() - 1].rect.right;
            fill_rounded(cg, to_view(area), 8.);
        }
        for button in &buttons {
            let action = button.action;
            let frame = to_view(button.rect);
            let (x, y) = (frame.origin.x, frame.origin.y);
            let (width, height) = (frame.size.width, frame.size.height);
            if button.separator {
                CGContext::set_rgb_fill_color(Some(cg), 1., 1., 1., 0.25);
                CGContext::fill_rect(
                    Some(cg),
                    NSRect::new(NSPoint::new(x, y + 7.), NSSize::new(1., height - 14.)),
                );
            }
            let disabled = (action == Action::Undo && !editor.can_undo())
                || (action == Action::Redo && !editor.can_redo());
            let hover = hovered == Some(action) && !disabled;
            let down = pressed == Some(action) && hover;
            let selected = action.selected(editor);
            let primary = matches!(action, Action::Copy | Action::ConfirmText);
            let background = match (down, selected, primary, hover) {
                (true, ..) => Some((0.16, 0.28, 0.42)),
                (_, true, _, true) => Some((0.23, 0.47, 0.68)),
                (_, true, ..) => Some((0.15, 0.36, 0.57)),
                (_, _, true, true) => Some((0.08, 0.51, 0.93)),
                (_, _, true, _) => Some((0.04, 0.40, 0.78)),
                (_, _, _, true) => Some((0.24, 0.26, 0.30)),
                _ => None,
            };
            if let Some((r, g, b)) = background {
                CGContext::set_rgb_fill_color(Some(cg), r, g, b, 1.);
                fill_rounded(
                    cg,
                    NSRect::new(
                        NSPoint::new(x + 2., y + 3.),
                        NSSize::new(width - 4., height - 6.),
                    ),
                    7.,
                );
            }
            if let Action::Color(color) = action {
                draw_swatch(cg, frame, color, selected, down);
                continue;
            }
            if !matches!(
                action,
                Action::Width(_) | Action::FontSize(_) | Action::MosaicSize(_)
            ) {
                draw_icon(cg, frame, action, disabled);
                continue;
            }
            draw_title(frame, button.title, &font);
        }
        if pressed.is_none()
            && let Some(button) = buttons.iter().find(|b| Some(b.action) == hovered)
        {
            let width = 60.;
            let height = 26.;
            let left = ((button.rect.left + button.rect.right - width) / 2.)
                .clamp(0., (self.screen.width - width).max(0.));
            let top = if self.rect.top >= height + 5. {
                self.rect.top - height - 5.
            } else {
                (self.rect.bottom + 5.).min(self.screen.height - height)
            };
            let frame = to_view(Rect {
                left,
                top,
                right: left + width,
                bottom: top + height,
            });
            CGContext::set_rgb_fill_color(Some(cg), 0.07, 0.08, 0.1, 0.98);
            fill_rounded(cg, frame, 6.);
            let title = match button.action {
                Action::Width(_) => format!("{}线", button.title),
                Action::FontSize(_) => format!("{}号字", button.title),
                Action::MosaicSize(_) => format!("{}色块", button.title),
                _ => button.title.to_owned(),
            };
            draw_title(frame, &title, &font);
        }
    }
}

fn draw_title(frame: NSRect, title: &str, font: &NSFont) {
    let text = NSString::from_str(title);
    let color = NSColor::whiteColor();
    // SAFETY: 属性键对应 NSFont 和 NSColor，使用当前视图的绘图上下文。
    let attrs = NSDictionary::<NSString, AnyObject>::from_slices(
        &unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] },
        &[font, &*color],
    );
    let size = unsafe { text.sizeWithAttributes(Some(&attrs)) };
    let origin = NSPoint::new(
        frame.origin.x + (frame.size.width - size.width) / 2.,
        frame.origin.y + (frame.size.height - size.height) / 2.,
    );
    unsafe { text.drawAtPoint_withAttributes(origin, Some(&attrs)) };
}

// 20 pt 画布，左上原点。路径直接在视图的 backing scale 下栅格化。
fn draw_icon(context: &CGContext, frame: NSRect, action: Action, disabled: bool) {
    let cg = Some(context);
    CGContext::save_g_state(cg);
    CGContext::translate_ctm(
        cg,
        (frame.origin.x + frame.size.width / 2.).round() - 10.,
        (frame.origin.y + frame.size.height / 2.).round() + 10.,
    );
    CGContext::scale_ctm(cg, 1., -1.);
    CGContext::set_line_width(cg, 1.8);
    CGContext::set_line_cap(cg, CGLineCap::Round);
    CGContext::set_line_join(cg, CGLineJoin::Round);
    CGContext::set_rgb_stroke_color(cg, 1., 1., 1., if disabled { 0.36 } else { 1. });
    CGContext::set_rgb_fill_color(cg, 1., 1., 1., 1.);
    let rect = |x, y, w, h| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
    let line = |points: &[(f64, f64)]| {
        CGContext::move_to_point(cg, points[0].0, points[0].1);
        for &(x, y) in &points[1..] {
            CGContext::add_line_to_point(cg, x, y);
        }
        CGContext::stroke_path(cg);
    };
    match action {
        Action::Tool(Tool::Arrow) => {
            line(&[(3., 17.), (17., 3.)]);
            line(&[(7., 3.), (17., 3.), (17., 13.)]);
        }
        Action::Tool(Tool::Rectangle) => CGContext::stroke_rect(cg, rect(2., 4., 16., 12.)),
        Action::Tool(Tool::Ellipse) => {
            CGContext::stroke_ellipse_in_rect(cg, rect(2., 4., 16., 12.))
        }
        Action::Tool(Tool::Freehand) => {
            line(&[
                (2., 18.),
                (3., 13.),
                (14., 2.),
                (18., 6.),
                (7., 17.),
                (2., 18.),
            ]);
            line(&[(11., 5.), (15., 9.)]);
        }
        Action::Tool(Tool::Text) => {
            line(&[(3., 6.), (3., 3.), (17., 3.), (17., 6.)]);
            line(&[(10., 3.), (10., 17.)]);
            line(&[(7., 17.), (13., 17.)]);
        }
        Action::Tool(Tool::Mosaic) => {
            for (x, y) in [(2., 2.), (13., 2.), (7.5, 7.5), (2., 13.), (13., 13.)] {
                CGContext::fill_rect(cg, rect(x, y, 5., 5.));
            }
        }
        Action::Tool(Tool::Blackout) => CGContext::fill_rect(cg, rect(2., 5., 16., 10.)),
        Action::Undo | Action::Redo => {
            if action == Action::Redo {
                CGContext::translate_ctm(cg, 20., 0.);
                CGContext::scale_ctm(cg, -1., 1.);
            }
            line(&[(7., 2.), (2., 7.), (7., 12.)]);
            CGContext::move_to_point(cg, 2., 7.);
            CGContext::add_line_to_point(cg, 11., 7.);
            CGContext::add_curve_to_point(cg, 19., 7., 19., 17., 11., 17.);
            CGContext::add_line_to_point(cg, 8., 17.);
            CGContext::stroke_path(cg);
        }
        Action::Cancel | Action::CancelText => {
            line(&[(4., 4.), (16., 16.)]);
            line(&[(4., 16.), (16., 4.)]);
        }
        Action::Pin => {
            line(&[
                (10., 2.),
                (18., 10.),
                (15., 10.),
                (11., 14.),
                (11., 17.),
                (3., 9.),
                (6., 9.),
                (10., 5.),
                (10., 2.),
            ]);
            line(&[(7., 13.), (2., 18.)]);
        }
        Action::Save => {
            line(&[(10., 2.), (10., 13.)]);
            line(&[(5., 8.), (10., 13.), (15., 8.)]);
            line(&[(2., 13.), (2., 17.), (18., 17.), (18., 13.)]);
        }
        Action::Copy => {
            CGContext::stroke_rect(cg, rect(7., 7., 10., 11.));
            line(&[(4., 13.), (3., 13.), (3., 2.), (13., 2.), (13., 4.)]);
        }
        Action::ConfirmText => line(&[(2., 10.), (8., 16.), (18., 4.)]),
        _ => unreachable!("样式选项单独绘制"),
    }
    CGContext::restore_g_state(cg);
}
fn draw_swatch(cg: &CGContext, frame: NSRect, color: Color, selected: bool, down: bool) {
    let circle = |diameter| {
        NSRect::new(
            NSPoint::new(
                frame.origin.x + (frame.size.width - diameter) / 2.,
                frame.origin.y + (frame.size.height - diameter) / 2.,
            ),
            NSSize::new(diameter, diameter),
        )
    };
    let diameter = (frame.size.width - 8.).min(if down { 12. } else { 16. });
    let (r, g, b) = color.rgb();
    CGContext::set_rgb_fill_color(Some(cg), r, g, b, 1.);
    CGContext::fill_ellipse_in_rect(Some(cg), circle(diameter));
    CGContext::set_rgb_stroke_color(Some(cg), 1., 1., 1., if selected { 1. } else { 0.4 });
    CGContext::set_line_width(Some(cg), if selected { 2. } else { 1. });
    CGContext::stroke_ellipse_in_rect(
        Some(cg),
        circle(if selected { diameter + 5. } else { diameter }),
    );
}

fn fill_rounded(cg: &CGContext, frame: NSRect, radius: f64) {
    let (x, y) = (frame.origin.x, frame.origin.y);
    let (right, top) = (x + frame.size.width, y + frame.size.height);
    let cg = Some(cg);
    CGContext::begin_path(cg);
    CGContext::move_to_point(cg, x + radius, y);
    CGContext::add_arc_to_point(cg, right, y, right, top, radius);
    CGContext::add_arc_to_point(cg, right, top, x, top, radius);
    CGContext::add_arc_to_point(cg, x, top, x, y, radius);
    CGContext::add_arc_to_point(cg, x, y, right, y, radius);
    CGContext::close_path(cg);
    CGContext::fill_path(cg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_and_styles_keep_their_targets_and_selection_after_layout_changes() {
        let mut editor = Editor::default();
        for &(action, _) in TOOLS {
            let Action::Tool(tool) = action else {
                unreachable!()
            };
            editor.select_tool(tool);
            for width in [320., 640., 1440.] {
                let area = Rect::between(Point::new(0., 0.), Point::new(width, 240.));
                let bar = Toolbar::new(
                    area,
                    Size {
                        width,
                        height: 240.,
                    },
                    &editor,
                );
                let buttons = bar.buttons();
                assert!(
                    buttons
                        .iter()
                        .any(|b| b.action == action && b.action.selected(&editor))
                );
                for group in bar.groups {
                    let selected = group.iter().filter(|(a, _)| a.selected(&editor)).count();
                    assert_eq!(selected, usize::from(*group != HISTORY && *group != FINISH));
                }
                for b in buttons {
                    assert!(!b.title.is_empty());
                    let r = b.rect;
                    assert_eq!(
                        bar.hit(Point::new((r.left + r.right) / 2., (r.top + r.bottom) / 2.)),
                        Some(b.action)
                    );
                }
            }
        }
    }

    #[test]
    fn places_below_then_above_then_inside_and_keeps_buttons_on_screen() {
        let screen = Size {
            width: 640.,
            height: 480.,
        };
        let layout = |left, top, right, bottom| {
            Toolbar::new(
                Rect {
                    left,
                    top,
                    right,
                    bottom,
                },
                screen,
                &Editor::default(),
            )
            .rect
        };
        let below = layout(2., 20., 70., 80.);
        assert_eq!(below.left, 0.);
        assert!(below.top > 80.);
        let above = layout(540., 300., 640., 470.);
        assert!(above.bottom < 300.);
        assert_eq!(above.right, 640.);
        let inside = layout(0., 0., 640., 480.);
        assert!(inside.top > 0. && inside.bottom < 480.);
        assert!(inside.left >= 0. && inside.right <= 640.);
    }

    #[test]
    fn every_button_is_clickable_at_screen_edges_and_after_wrapping() {
        for (width, height) in [(320., 240.), (512., 320.), (640., 480.), (1440., 900.)] {
            let screen = Size { width, height };
            let area = Rect::between(Point::new(0., 0.), Point::new(width, height));
            for selection in [
                area,
                Rect::between(Point::new(0., 0.), Point::new(20., 30.)),
                Rect::between(
                    Point::new(width, height),
                    Point::new(width - 20., height - 30.),
                ),
            ] {
                let bar = Toolbar::new(selection, screen, &Editor::default());
                let buttons = bar.buttons();
                assert_eq!(buttons.len(), 22);
                for button in buttons {
                    let r = button.rect;
                    assert!(area.contains(Point::new(r.left, r.top)));
                    assert!(area.contains(Point::new(r.right, r.bottom)));
                    assert!(r.right - r.left >= 20. && r.bottom - r.top >= 30.);
                    for point in [
                        Point::new(r.left + 1., r.top + 1.),
                        Point::new(r.right - 1., r.bottom - 1.),
                    ] {
                        assert_eq!(bar.hit(point), Some(button.action));
                    }
                }
            }
        }
    }
}
