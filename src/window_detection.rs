//! 采集一次 Quartz 窗口布局，按前后顺序在目标显示器的局部逻辑坐标中命中。

use crate::{
    display::Display,
    geometry::{Point, Rect, Size},
};
use objc2_app_kit::NSRunningApplication;
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect,
};
use objc2_core_graphics::{
    CGDisplayBounds, CGRectMakeWithDictionaryRepresentation, CGWindowLevelForKey, CGWindowLevelKey,
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID, kCGWindowAlpha,
    kCGWindowBounds, kCGWindowLayer, kCGWindowOwnerName, kCGWindowOwnerPID,
};
use objc2_foundation::ns_string;

#[derive(Debug, Default)]
pub struct WindowSnapshot {
    // 保留 OnScreenOnly 的从前到后顺序，包括同一 layer 内的顺序。
    regions: Vec<Rect>,
}

impl WindowSnapshot {
    pub fn capture(display: Display) -> Self {
        let screen = CGDisplayBounds(display.id);
        let Some(windows) = CGWindowListCopyWindowInfo(
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
            kCGNullWindowID,
        ) else {
            return Self::default();
        };
        // SAFETY: Quartz 返回的数组元素是 CFDictionary，均为有效的 CFType。
        let windows = unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(windows) };
        // 程序坞的名称随系统语言变化，其全屏窗口可能排在普通窗口之前。
        let dock = NSRunningApplication::runningApplicationsWithBundleIdentifier(ns_string!(
            "com.apple.dock"
        ));
        let mut excluded_pids = vec![std::process::id()];
        excluded_pids.extend(dock.iter().map(|app| app.processIdentifier() as u32));
        let normal = CGWindowLevelForKey(CGWindowLevelKey::NormalWindowLevelKey);
        let bounds = windows.iter().filter_map(|window| {
            let info = window.downcast_ref::<CFDictionary>()?;
            // SAFETY: 这些键是 Core Graphics 提供的静态 CFString。
            let (pid, layer, alpha, owner, bounds) = unsafe {
                (
                    kCGWindowOwnerPID,
                    kCGWindowLayer,
                    kCGWindowAlpha,
                    kCGWindowOwnerName,
                    kCGWindowBounds,
                )
            };
            let pid = value::<CFNumber>(info, pid)?.as_i32()? as u32;
            let layer = value::<CFNumber>(info, layer)?.as_i32()?;
            let alpha = value::<CFNumber>(info, alpha)?.as_f64()?;
            let owner = value::<CFString>(info, owner).map(ToString::to_string);
            if !is_candidate(pid, &excluded_pids, layer, normal, alpha, owner.as_deref()) {
                return None;
            }
            let bounds = value::<CFDictionary>(info, bounds)?;
            let mut rect = CGRect::ZERO;
            // SAFETY: kCGWindowBounds 是 Quartz 生成的 CGRect 字典，输出指针指向本地 CGRect。
            unsafe { CGRectMakeWithDictionaryRepresentation(Some(bounds), &mut rect) }
                .then_some(rect)
        });
        Self::from_bounds(
            screen,
            Size {
                width: display.frame.size.width,
                height: display.frame.size.height,
            },
            bounds,
        )
    }

    pub(crate) fn from_bounds(
        screen: CGRect,
        logical: Size,
        front_to_back: impl IntoIterator<Item = CGRect>,
    ) -> Self {
        let mut snapshot = Self::default();
        if !valid_bounds(screen) || !(logical.width > 0. && logical.height > 0.) {
            return snapshot;
        }
        let sx = logical.width / screen.size.width;
        let sy = logical.height / screen.size.height;
        for bounds in front_to_back.into_iter().filter(|r| valid_bounds(*r)) {
            // 两个 Quartz 矩形共享全局左上原点。先减去目标屏幕原点，再裁到 AppKit 局部点。
            let x = bounds.origin.x - screen.origin.x;
            let y = bounds.origin.y - screen.origin.y;
            let rect = Rect {
                left: (x * sx).max(0.),
                top: (y * sy).max(0.),
                right: ((x + bounds.size.width) * sx).min(logical.width),
                bottom: ((y + bounds.size.height) * sy).min(logical.height),
            };
            if rect.has_area() {
                snapshot.regions.push(rect);
            }
        }
        snapshot
    }

    pub fn hit(&self, point: Point) -> Option<Rect> {
        self.regions
            .iter()
            .copied()
            .find(|r| (r.left..r.right).contains(&point.x) && (r.top..r.bottom).contains(&point.y))
    }
}

fn valid_bounds(rect: CGRect) -> bool {
    let (w, h) = (rect.size.width, rect.size.height);
    rect.origin.x.is_finite()
        && rect.origin.y.is_finite()
        && w.is_finite()
        && h.is_finite()
        && w > 0.
        && h > 0.
}

fn is_candidate(
    pid: u32,
    excluded_pids: &[u32],
    layer: i32,
    normal: i32,
    alpha: f64,
    owner: Option<&str>,
) -> bool {
    // 保留应用自己的浮动面板和模态对话框。窗口标题可能缺失，不用于筛选。
    !excluded_pids.contains(&pid)
        && pid != 0
        && layer >= normal
        && alpha.is_finite()
        && alpha > 0.
        && !matches!(
            owner,
            Some(
                "Dock"
                    | "Window Server"
                    | "WindowServer"
                    | "SystemUIServer"
                    | "Control Center"
                    | "ControlCenter"
                    | "Notification Center"
                    | "NotificationCenter"
                    | "Spotlight"
            )
        )
}

fn value<'a, T: objc2_core_foundation::ConcreteType>(
    dictionary: &'a CFDictionary,
    key: &CFString,
) -> Option<&'a T> {
    // SAFETY: Quartz 窗口字典使用 CFString 键和 CFType 值。字典在借用期间保持不变。
    let raw = unsafe { dictionary.value(std::ptr::from_ref(key).cast()) };
    unsafe { raw.cast::<CFType>().as_ref() }?.downcast_ref()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::PixelRect;
    use objc2_core_foundation::{CGPoint, CGSize};

    fn rect(x: f64, y: f64, width: f64, height: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(width, height))
    }

    #[test]
    fn window_hit_preserves_front_to_back_order_and_uses_half_open_edges() {
        let windows = WindowSnapshot::from_bounds(
            rect(0., 0., 100., 80.),
            Size {
                width: 100.,
                height: 80.,
            },
            [rect(10., 10., 40., 40.), rect(30., 20., 50., 50.)],
        );
        let front = Rect::between(Point::new(10., 10.), Point::new(50., 50.));
        let back = Rect::between(Point::new(30., 20.), Point::new(80., 70.));
        assert_eq!(windows.hit(Point::new(20., 20.)), Some(front));
        assert_eq!(windows.hit(Point::new(40., 30.)), Some(front));
        assert_eq!(windows.hit(Point::new(50., 30.)), Some(back));
        assert_eq!(windows.hit(Point::new(80., 30.)), None);
        assert_eq!(windows.hit(Point::new(0., 0.)), None);
    }

    #[test]
    fn clipping_negative_display_origins_and_mapping_to_mixed_scale_images() {
        let window = rect(-120.5, -100.5, 150.75, 120.75);
        let logical = Size {
            width: 100.,
            height: 80.,
        };
        let external = WindowSnapshot::from_bounds(
            rect(-100., -80., 100., 80.),
            logical,
            [
                rect(-100., -80., 0., 70.),
                rect(f64::NAN, 0., 10., 10.),
                window,
            ],
        );
        let main = WindowSnapshot::from_bounds(rect(0., 0., 100., 80.), logical, [window]);
        let external_hit = external.hit(Point::new(0., 0.)).unwrap();
        let main_hit = main.hit(Point::new(0., 0.)).unwrap();
        assert_eq!(
            external_hit,
            Rect::between(Point::new(0., 0.), Point::new(100., 80.))
        );
        assert_eq!(
            main_hit,
            Rect::between(Point::new(0., 0.), Point::new(30.25, 20.25))
        );
        assert_eq!(external.hit(Point::new(100., 79.)), None);
        assert_eq!(main.hit(Point::new(12., 80.)), None);
        assert_eq!(
            external_hit.pixels(logical, (100, 80)),
            Some(PixelRect {
                x: 0,
                y: 0,
                width: 100,
                height: 80
            })
        );
        assert_eq!(
            main_hit.pixels(logical, (200, 160)),
            Some(PixelRect {
                x: 0,
                y: 0,
                width: 61,
                height: 41
            })
        );

        let offset = WindowSnapshot::from_bounds(
            rect(-140., -180., 200., 160.),
            logical,
            [rect(60., -180., 40., 40.), rect(-100., -120., 80., 40.)],
        );
        assert_eq!(
            offset.hit(Point::new(25., 40.)),
            Some(Rect::between(Point::new(20., 30.), Point::new(60., 50.)))
        );
        assert_eq!(offset.regions.len(), 1);
    }

    #[test]
    fn localized_dock_does_not_cover_normal_windows() {
        let screen = rect(0., 0., 1920., 1080.);
        let dock_pid = 10;
        let windows = [
            (dock_pid, "程序坞", 20, screen),
            (11, "Zed", 0, rect(165., 32., 1291., 864.)),
            (12, "ChatGPT", 0, rect(204., 30., 1512., 882.)),
        ];
        let bounds = windows
            .into_iter()
            .filter_map(|(pid, owner, layer, bounds)| {
                is_candidate(pid, &[42, dock_pid], layer, 0, 1., Some(owner)).then_some(bounds)
            });
        let snapshot = WindowSnapshot::from_bounds(
            screen,
            Size {
                width: 1920.,
                height: 1080.,
            },
            bounds,
        );
        assert_eq!(
            snapshot.hit(Point::new(858., 790.)),
            Some(Rect::between(
                Point::new(165., 32.),
                Point::new(1456., 896.)
            ))
        );
        assert_eq!(
            snapshot.hit(Point::new(1600., 500.)),
            Some(Rect::between(
                Point::new(204., 30.),
                Point::new(1716., 912.)
            ))
        );
        assert_eq!(snapshot.hit(Point::new(50., 500.)), None);
    }

    #[test]
    fn filtering_keeps_normal_windows_and_untitled_dialogs() {
        const US: u32 = 42;
        const APP: u32 = 7;
        assert!(is_candidate(APP, &[US], 0, 0, 1., Some("Finder")));
        assert!(is_candidate(APP, &[US], 8, 0, 1., None));
        assert!(!is_candidate(US, &[US], 0, 0, 1., None));
        assert!(!is_candidate(APP, &[US], -1, 0, 1., Some("Finder")));
        assert!(!is_candidate(APP, &[US], 0, 0, 0., None));
        for owner in ["Dock", "Window Server", "ControlCenter", "SystemUIServer"] {
            assert!(!is_candidate(APP, &[US], 0, 0, 1., Some(owner)));
        }
    }
}
