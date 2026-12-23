//! AppKit 全局坐标以主屏左下角为原点。选区使用目标显示器局部的左上原点。

use crate::geometry::{PixelMapping, Point, Rect, Size};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSEvent, NSScreen};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayCopyDisplayMode, CGDisplayMode, CGImage, CGMainDisplayID,
};
use objc2_foundation::{NSNumber, NSPoint, NSRect, NSSize, ns_string};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    pub id: CGDirectDisplayID,
    pub frame: NSRect,
    pub pixels: (usize, usize),
    pub backing_scale: f64,
}

impl Display {
    fn from_screen(screen: &NSScreen) -> Result<Self, String> {
        let id = screen_id(screen).ok_or("无法读取目标显示器 ID")?;
        Ok(Self {
            id,
            frame: screen.frame(),
            pixels: pixel_size(id)?,
            backing_scale: screen.backingScaleFactor(),
        })
    }

    pub fn under_pointer(mtm: MainThreadMarker) -> Result<Self, String> {
        let point = NSEvent::mouseLocation();
        let screens = NSScreen::screens(mtm);
        let screen = screen_containing(screens.iter(), point, |screen| screen.frame())
            .ok_or("鼠标不在可用的显示器内")?;
        Self::from_screen(&screen)
    }

    pub fn current_screen(self, mtm: MainThreadMarker) -> Result<Retained<NSScreen>, String> {
        let screen = NSScreen::screens(mtm)
            .iter()
            .find(|screen| screen_id(screen) == Some(self.id))
            .ok_or("目标显示器已断开")?;
        self.validate_geometry(Self::from_screen(&screen)?)?;
        Ok(screen)
    }

    fn validate_geometry(self, current: Self) -> Result<(), String> {
        if self == current {
            Ok(())
        } else {
            Err("目标显示器的位置、尺寸或缩放已变化".into())
        }
    }
}

fn screen_id(screen: &NSScreen) -> Option<CGDirectDisplayID> {
    let number = screen
        .deviceDescription()
        .objectForKey(ns_string!("NSScreenNumber"))?
        .downcast::<NSNumber>()
        .ok()?;
    Some(number.unsignedIntValue())
}

fn screen_containing<T>(
    screens: impl IntoIterator<Item = T>,
    point: NSPoint,
    frame: impl Fn(&T) -> NSRect,
) -> Option<T> {
    screens.into_iter().find(|screen| {
        let frame = frame(screen);
        // 鼠标坐标包含左、上边界。半开区间让共边只归属一块屏幕。
        (frame.origin.x..frame.origin.x + frame.size.width).contains(&point.x)
            && point.y > frame.origin.y
            && point.y <= frame.origin.y + frame.size.height
    })
}

pub fn main_capture() -> Result<(CGDirectDisplayID, (usize, usize)), String> {
    let id = CGMainDisplayID();
    Ok((id, pixel_size(id)?))
}

fn pixel_size(id: CGDirectDisplayID) -> Result<(usize, usize), String> {
    let mode = CGDisplayCopyDisplayMode(id).ok_or("无法读取目标显示器模式")?;
    let pixels = (
        CGDisplayMode::pixel_width(Some(&mode)),
        CGDisplayMode::pixel_height(Some(&mode)),
    );
    if pixels.0 == 0 || pixels.1 == 0 {
        return Err("目标显示器像素尺寸无效".into());
    }
    Ok(pixels)
}

pub fn image_size(image: &CGImage) -> (usize, usize) {
    (CGImage::width(Some(image)), CGImage::height(Some(image)))
}

pub fn mapping(bounds: NSRect, image: &CGImage) -> PixelMapping {
    PixelMapping {
        overlay: Size {
            width: bounds.size.width,
            height: bounds.size.height,
        },
        image: image_size(image),
    }
}

pub fn logical_point(bounds: NSRect, point: NSPoint) -> Point {
    Point::new(
        point.x - bounds.origin.x,
        bounds.origin.y + bounds.size.height - point.y,
    )
}

pub fn view_rect(bounds: NSRect, rect: Rect) -> NSRect {
    NSRect::new(
        NSPoint::new(
            bounds.origin.x + rect.left,
            bounds.origin.y + bounds.size.height - rect.bottom,
        ),
        NSSize::new(rect.right - rect.left, rect.bottom - rect.top),
    )
}

pub fn check_dimensions(expected: (usize, usize), actual: (usize, usize)) -> Result<(), String> {
    if expected.0 == 0 || expected.1 == 0 {
        return Err("目标显示器像素尺寸无效".into());
    }
    if actual != expected {
        return Err(format!(
            "截图尺寸不符，期望 {}×{}，实际 {}×{}",
            expected.0, expected.1, actual.0, actual.1
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::PixelRect;

    const MAIN: Display = Display {
        id: 19,
        frame: NSRect::new(NSPoint::ZERO, NSSize::new(1728., 1117.)),
        pixels: (3456, 2234),
        backing_scale: 2.,
    };

    fn external(x: f64, y: f64) -> Display {
        Display {
            id: 42,
            frame: NSRect::new(NSPoint::new(x, y), NSSize::new(1920., 1080.)),
            pixels: (3840, 2160),
            backing_scale: 2.,
        }
    }

    #[test]
    fn pointer_selects_each_extended_display_independently_of_array_order() {
        for display in [
            external(-1920., -120.),
            external(1728., 80.),
            external(-40., 1117.),
            external(85., -1080.),
        ] {
            for screens in [[MAIN, display], [display, MAIN]] {
                for target in screens {
                    let point =
                        NSPoint::new(target.frame.origin.x + 200., target.frame.origin.y + 150.);
                    assert_eq!(screen_containing(screens, point, |d| d.frame), Some(target));
                }
                assert_eq!(
                    screen_containing(screens, NSPoint::new(-5000., 0.), |d| d.frame),
                    None
                );
            }
        }
    }

    #[test]
    fn shared_edges_belong_to_one_screen_and_top_row_is_selectable() {
        let left = external(-1920., 0.);
        let down = external(0., -1080.);
        let screens = [left, down, MAIN];
        for (point, expected) in [
            (NSPoint::new(0., 100.), MAIN),
            (NSPoint::new(100., 0.), down),
            (NSPoint::new(100., 1117.), MAIN),
        ] {
            assert_eq!(
                screen_containing(screens, point, |d| d.frame),
                Some(expected)
            );
        }
    }

    #[test]
    fn mixed_scale_layouts_keep_selection_and_pin_rects_on_the_target() {
        for display in [
            MAIN,
            external(-1920., 0.),
            Display {
                pixels: (1920, 1080),
                backing_scale: 1.,
                ..external(1728., 80.)
            },
            Display {
                pixels: (2400, 1620),
                ..external(-150., 1117.)
            },
        ] {
            let frame = display.frame;
            let map = PixelMapping {
                overlay: Size {
                    width: frame.size.width,
                    height: frame.size.height,
                },
                image: display.pixels,
            };
            let top_left = NSPoint::new(
                frame.origin.x + 16.,
                frame.origin.y + frame.size.height - 20.,
            );
            let bottom_right = NSPoint::new(top_left.x + 40., top_left.y - 40.);
            let local = Rect::between(
                logical_point(frame, top_left),
                logical_point(frame, bottom_right),
            );
            let pixels = local.pixels(map.overlay, map.image).unwrap();
            let (sx, sy) = (
                display.pixels.0 as f64 / frame.size.width,
                display.pixels.1 as f64 / frame.size.height,
            );
            assert_eq!(
                pixels,
                PixelRect {
                    x: (16. * sx) as usize,
                    y: (20. * sy) as usize,
                    width: (40. * sx) as usize,
                    height: (40. * sy) as usize,
                }
            );
            assert_eq!(
                map.local_pixel(Point::new(36., 40.), pixels),
                Point::new(20. * sx, 20. * sy)
            );
            assert_eq!(
                view_rect(frame, map.logical_rect(pixels)),
                NSRect::new(
                    NSPoint::new(top_left.x, bottom_right.y),
                    NSSize::new(40., 40.),
                )
            );
            let full_screen = Rect::between(
                logical_point(frame, frame.origin),
                logical_point(
                    frame,
                    NSPoint::new(
                        frame.origin.x + frame.size.width,
                        frame.origin.y + frame.size.height,
                    ),
                ),
            )
            .pixels(map.overlay, map.image)
            .unwrap();
            assert_eq!((full_screen.width, full_screen.height), display.pixels);
        }
    }

    #[test]
    fn display_snapshot_rejects_changes_to_identity_position_size_or_scale() {
        let display = external(-1920., 0.);
        assert!(display.validate_geometry(display).is_ok());
        for changed in [
            Display {
                id: MAIN.id,
                ..display
            },
            external(1728., 0.),
            Display {
                frame: NSRect::new(display.frame.origin, NSSize::new(1600., 900.)),
                ..display
            },
            Display {
                pixels: (1920, 1080),
                ..display
            },
            Display {
                backing_scale: 1.,
                ..display
            },
        ] {
            assert!(display.validate_geometry(changed).is_err());
        }
    }

    #[test]
    fn accepts_full_pixel_size() {
        assert!(check_dimensions((3840, 2160), (3840, 2160)).is_ok());
    }

    #[test]
    fn rejects_logical_size_and_wrong_height() {
        assert!(check_dimensions((3840, 2160), (1920, 1080)).is_err());
        assert!(check_dimensions((3840, 2160), (3840, 1080)).is_err());
    }

    #[test]
    fn rejects_empty_mode() {
        assert!(check_dimensions((0, 2160), (0, 2160)).is_err());
    }
}
