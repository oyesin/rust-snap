use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSColor, NSFont, NSFontAttributeName, NSForegroundColorAttributeName, NSStringDrawing,
};
use objc2_core_graphics::CGContext;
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
    fn width(self) -> f64 {
        match self {
            Self::Color(_) => 28.,
            Self::Width(_) | Self::FontSize(_) | Self::MosaicSize(_) => 32.,
            Self::Tool(Tool::Mosaic) => 56.,
            Self::Tool(_) => 36.,
            _ => 48.,
        }
    }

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
    (Action::Color(Color::Red), ""),
    (Action::Color(Color::Yellow), ""),
    (Action::Color(Color::Green), ""),
    (Action::Color(Color::Blue), ""),
    (Action::Color(Color::White), ""),
    (Action::Color(Color::Black), ""),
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
const GAP: f64 = 10.;

fn row_width(groups: &[Group]) -> f64 {
    groups
        .iter()
        .copied()
        .flatten()
        .map(|(action, _)| action.width())
        .sum()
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
        let full_width = row_width(groups);
        let row_limit = if screen.width >= full_width * 0.82 {
            full_width
        } else {
            screen.width * 1.4
        };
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
            let mut offset = 0.;
            let mut left = r.left;
            for (group, &items) in groups.iter().enumerate() {
                for (index, &(action, title)) in items.iter().enumerate() {
                    offset += action.width();
                    let right = r.left + (r.right - r.left) * (offset / width);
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
    ) {
        CGContext::set_rgb_fill_color(Some(cg), 0.09, 0.10, 0.13, 0.97);
        fill_rounded(cg, to_view(self.rect), 10.);
        let font = NSFont::boldSystemFontOfSize(13.);
        for button in self.buttons() {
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
            let down = pressed == Some(action) && !disabled;
            let selected = action.selected(editor);
            if let Action::Color(color) = action {
                draw_swatch(cg, frame, color, selected, down);
                continue;
            }
            if selected || down || matches!(action, Action::Copy | Action::ConfirmText) {
                let (r, g, b) = if down {
                    (0.23, 0.29, 0.36)
                } else if selected {
                    (0.19, 0.36, 0.53)
                } else {
                    (0.04, 0.40, 0.78)
                };
                CGContext::set_rgb_fill_color(Some(cg), r, g, b, 1.);
                fill_rounded(
                    cg,
                    NSRect::new(
                        NSPoint::new(x + 4., y + 4.),
                        NSSize::new(width - 8., height - 8.),
                    ),
                    6.,
                );
            }
            let text = NSString::from_str(button.title);
            let color = if disabled {
                NSColor::grayColor()
            } else {
                NSColor::whiteColor()
            };
            // SAFETY: 属性键分别对应 NSFont 和 NSColor，使用当前 NSView 绘图上下文。
            let attrs = NSDictionary::<NSString, AnyObject>::from_slices(
                &unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] },
                &[&*font, &*color],
            );
            let size = unsafe { text.sizeWithAttributes(Some(&attrs)) };
            let origin = NSPoint::new(
                x + (width - size.width) / 2.,
                y + (height - size.height) / 2.,
            );
            unsafe { text.drawAtPoint_withAttributes(origin, Some(&attrs)) };
        }
    }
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
