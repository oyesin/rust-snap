use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSColor, NSFont, NSFontAttributeName, NSForegroundColorAttributeName, NSStringDrawing,
};
use objc2_core_graphics::CGContext;
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

use crate::geometry::{Point, Rect, Size};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Arrow,
    Undo,
    Cancel,
    Save,
    Copy,
}

const BUTTONS: [(Action, &str); 5] = [
    (Action::Arrow, "箭头"),
    (Action::Undo, "撤销"),
    (Action::Cancel, "取消"),
    (Action::Save, "保存"),
    (Action::Copy, "复制"),
];
const GAP: f64 = 10.;

#[derive(Clone, Copy)]
pub struct Toolbar {
    pub rect: Rect,
}

impl Toolbar {
    pub fn new(selection: Rect, screen: Size) -> Self {
        let width = screen.width.min(280.);
        let height = screen.height.min(40.);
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
        }
    }

    pub fn hit(self, point: Point) -> Option<Action> {
        let r = self.rect;
        if !r.contains(point) {
            return None;
        }
        let index = ((point.x - r.left) * BUTTONS.len() as f64 / (r.right - r.left)) as usize;
        Some(BUTTONS[index.min(BUTTONS.len() - 1)].0)
    }
}

pub fn draw(cg: &CGContext, frame: NSRect, active: bool, can_undo: bool, pressed: Option<Action>) {
    CGContext::set_rgb_fill_color(Some(cg), 0.09, 0.10, 0.13, 0.97);
    fill_rounded(cg, frame, 10.);
    let font = NSFont::boldSystemFontOfSize(13.);
    let width = frame.size.width / BUTTONS.len() as f64;
    for (index, (action, title)) in BUTTONS.into_iter().enumerate() {
        let x = frame.origin.x + index as f64 * width;
        let y = frame.origin.y;
        let disabled = action == Action::Undo && !can_undo;
        let down = pressed == Some(action) && !disabled;
        let selected = active && action == Action::Arrow;
        if selected || down || action == Action::Copy {
            let (r, g, b) = if down {
                (0.23, 0.29, 0.36)
            } else if selected {
                (0.80, 0.15, 0.16)
            } else {
                (0.04, 0.40, 0.78)
            };
            CGContext::set_rgb_fill_color(Some(cg), r, g, b, 1.);
            fill_rounded(
                cg,
                NSRect::new(
                    NSPoint::new(x + 4., y + 4.),
                    NSSize::new(width - 8., frame.size.height - 8.),
                ),
                6.,
            );
        }
        let text = NSString::from_str(title);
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
            y + (frame.size.height - size.height) / 2.,
        );
        unsafe { text.drawAtPoint_withAttributes(origin, Some(&attrs)) };
    }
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
}
