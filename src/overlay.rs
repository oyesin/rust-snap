use std::cell::{Cell, RefCell};

use crate::{
    capture::Frame,
    clipboard, export,
    geometry::{PixelMapping, PixelRect, Point, Rect, Size},
    selection::{Handle, Selection},
};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::AnyObject,
};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSColor, NSEvent, NSEventModifierFlags as Modifiers, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSGraphicsContext, NSPanel, NSScreen,
    NSScreenSaverWindowLevel, NSStringDrawing, NSView, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior as Behavior, NSWindowStyleMask,
};
use objc2_core_graphics::{CGContext, CGImage, CGInterpolationQuality};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

struct Frozen {
    image: Frame,
    selection: Cell<Selection>,
    export_error: RefCell<Option<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Copy,
    Save,
    Cancel,
}

fn shortcut(code: u16, flags: Modifiers) -> Option<Action> {
    let modifiers =
        flags & (Modifiers::Command | Modifiers::Control | Modifiers::Option | Modifiers::Shift);
    match code {
        0x35 => Some(Action::Cancel),
        0x24 | 0x4c if modifiers.is_empty() => Some(Action::Copy),
        0x01 if modifiers == Modifiers::Command => Some(Action::Save), // kVK_ANSI_S
        _ => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    KeepOpen,
    Done,
}

impl Frozen {
    fn export(
        &self,
        write: impl FnOnce(&export::Screenshot) -> Result<Outcome, String>,
    ) -> Result<Outcome, String> {
        let Some(pixels) = self.selection.get().pixels() else {
            return Ok(Outcome::KeepOpen);
        };
        // 按键也可能发生在拖动中。模态对话框会接管 mouseUp，固定当前预览以便取消后继续编辑。
        self.selection.set(Selection::Selected(pixels));
        let shot = export::crop(&self.image, pixels)?;
        write(&shot)
    }
}

fn mapping(bounds: NSRect, image: &CGImage) -> PixelMapping {
    PixelMapping {
        overlay: Size {
            width: bounds.size.width,
            height: bounds.size.height,
        },
        image: (CGImage::width(Some(image)), CGImage::height(Some(image))),
    }
}

// 保持阶段 02 的 NSView 左下原点，只在 AppKit 边界转换坐标。
fn logical_point(bounds: NSRect, point: NSPoint) -> Point {
    Point::new(
        point.x - bounds.origin.x,
        bounds.origin.y + bounds.size.height - point.y,
    )
}

fn view_rect(bounds: NSRect, r: Rect) -> NSRect {
    NSRect::new(
        NSPoint::new(
            bounds.origin.x + r.left,
            bounds.origin.y + bounds.size.height - r.bottom,
        ),
        NSSize::new(r.right - r.left, r.bottom - r.top),
    )
}

define_class!(
    #[unsafe(super(NSView))]
    #[name = "RustSnapFrozenView"]
    #[thread_kind = MainThreadOnly]
    #[ivars = Frozen]
    struct FrozenView;
    impl FrozenView {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _: Option<&NSEvent>) -> bool { true }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) { self.pointer(event, Selection::down); }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) { self.pointer(event, Selection::drag); }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) { self.pointer(event, Selection::up); }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) {
            let Some(context) = NSGraphicsContext::currentContext() else { return };
            let cg = context.CGContext();
            let bounds = self.bounds();
            CGContext::set_interpolation_quality(Some(&cg), CGInterpolationQuality::None);
            CGContext::draw_image(Some(&cg), bounds, Some(&self.ivars().image));

            let pixels = self.ivars().selection.get().pixels();
            let preview = pixels.map(|r| mapping(bounds, &self.ivars().image).logical_rect(r));
            draw_mask(&cg, bounds, preview);
            if let (Some(rect), Some(pixels)) = (preview, pixels) {
                draw_selection(&cg, bounds, rect);
                let error = self.ivars().export_error.borrow().clone();
                draw_label(&cg, bounds, rect, pixels, error.as_deref());
            }
        }
    }
);

impl FrozenView {
    fn pointer(&self, event: &NSEvent, update: fn(&mut Selection, Point, PixelMapping)) {
        let bounds = self.bounds();
        let point = self.convertPoint_fromView(event.locationInWindow(), None);
        let mut selection = self.ivars().selection.get();
        update(
            &mut selection,
            logical_point(bounds, point),
            mapping(bounds, &self.ivars().image),
        );
        self.ivars().selection.set(selection);
        self.ivars().export_error.take();
        self.setNeedsDisplay(true);
    }

    fn save(&self, shot: &export::Screenshot) -> Result<Outcome, String> {
        let window = self.window().ok_or("截图窗口已关闭")?;
        // 屏保层级的非激活面板会挡住保存框。只隐藏窗口，会话继续持有原图和选区。
        window.orderOut(None);
        let app = NSApplication::sharedApplication(self.mtm());
        let was_active = app.isActive();
        app.activate();
        let result = export::save_from_panel(self.mtm(), shot);
        if !was_active && app.isActive() {
            app.deactivate();
        }
        match result? {
            export::SaveResult::Cancelled => Ok(Outcome::KeepOpen),
            export::SaveResult::Saved => Ok(Outcome::Done),
        }
    }

    fn handle(&self, action: Action) {
        let mtm = self.mtm();
        self.ivars().export_error.take();
        let result = match action {
            Action::Cancel => return crate::app::end_session(mtm),
            Action::Copy => self.ivars().export(|shot| {
                clipboard::copy(mtm, shot)?;
                Ok(Outcome::Done)
            }),
            Action::Save => self.ivars().export(|shot| self.save(shot)),
        };
        match result {
            Ok(Outcome::Done) => return crate::app::end_session(mtm),
            Ok(Outcome::KeepOpen) => (),
            Err(error) => {
                let operation = if action == Action::Copy {
                    "复制"
                } else {
                    "保存"
                };
                let message = format!("{operation}失败：{error}");
                eprintln!("RustSnap：{message}");
                self.ivars().export_error.replace(Some(message));
            }
        }
        // runModal 允许 AppKit 重入，已从窗口卸载的视图不应重新显示。
        if let Some(window) = self.window()
            && !window.isVisible()
        {
            window.makeKeyAndOrderFront(None);
        }
        self.setNeedsDisplay(true);
    }
}

fn draw_mask(cg: &CGContext, bounds: NSRect, selection: Option<Rect>) {
    // 奇偶填充在整屏遮罩中挖出选区，原图始终只绘制一次。
    CGContext::begin_path(Some(cg));
    CGContext::add_rect(Some(cg), bounds);
    if let Some(rect) = selection {
        CGContext::add_rect(Some(cg), view_rect(bounds, rect));
    }
    CGContext::set_rgb_fill_color(Some(cg), 0., 0., 0., 0.4);
    CGContext::eo_fill_path(Some(cg));
}

fn draw_selection(cg: &CGContext, bounds: NSRect, rect: Rect) {
    let border = view_rect(bounds, rect);
    CGContext::set_rgb_stroke_color(Some(cg), 0., 0., 0., 0.65);
    CGContext::stroke_rect_with_width(Some(cg), border, 3.);
    CGContext::set_rgb_stroke_color(Some(cg), 0.1, 0.8, 1., 1.);
    CGContext::stroke_rect_with_width(Some(cg), border, 1.5);

    CGContext::set_rgb_fill_color(Some(cg), 1., 1., 1., 1.);
    CGContext::set_rgb_stroke_color(Some(cg), 0., 0.43, 0.7, 1.);
    CGContext::set_line_width(Some(cg), 1.5);
    for (_, center) in Handle::positions(rect) {
        let dot = NSRect::new(
            NSPoint::new(
                bounds.origin.x + center.x - 4.,
                bounds.origin.y + bounds.size.height - center.y - 4.,
            ),
            NSSize::new(8., 8.),
        );
        CGContext::fill_ellipse_in_rect(Some(cg), dot);
        CGContext::stroke_ellipse_in_rect(Some(cg), dot);
    }
}

fn size_label(pixels: PixelRect) -> String {
    format!("{} × {}", pixels.width, pixels.height)
}

fn draw_label(cg: &CGContext, bounds: NSRect, r: Rect, pixels: PixelRect, error: Option<&str>) {
    let mut label = size_label(pixels);
    if let Some(message) = error {
        label.push_str("  ");
        label.push_str(message);
    }
    let text = NSString::from_str(&label);
    let font = NSFont::boldSystemFontOfSize(13.);
    let color = NSColor::whiteColor();
    // SAFETY: AppKit 属性键分别对应 NSFont 和 NSColor 实例。
    let attrs = NSDictionary::<NSString, AnyObject>::from_slices(
        &unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] },
        &[&*font, &*color],
    );
    let size = unsafe { text.sizeWithAttributes(Some(&attrs)) };
    let width = size.width.ceil() + 16.;
    let height = size.height.ceil() + 8.;
    let left = r.left.min(bounds.size.width - width).max(0.);
    let top = if r.top >= height + 8. {
        r.top - height - 8.
    } else if r.bottom + height + 8. <= bounds.size.height {
        r.bottom + 8.
    } else {
        r.top + 8.
    };
    let label = view_rect(
        bounds,
        Rect {
            left,
            top,
            right: left + width,
            bottom: top + height,
        },
    );
    CGContext::set_rgb_fill_color(Some(cg), 0., 0., 0., 0.85);
    CGContext::fill_rect(Some(cg), label);
    let origin = NSPoint::new(label.origin.x + 8., label.origin.y + 4.);
    unsafe { text.drawAtPoint_withAttributes(origin, Some(&attrs)) };
}

define_class!(
    #[unsafe(super(NSPanel))]
    #[name = "RustSnapPanel"]
    #[thread_kind = MainThreadOnly]
    pub struct Panel;
    impl Panel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool { true }

        #[unsafe(method(cancelOperation:))]
        fn cancel_operation(&self, _: Option<&objc2::runtime::AnyObject>) {
            crate::app::end_session(self.mtm());
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
            // Command 组合键会先经过 AppKit 的快捷键分派，可能不会到达 keyDown:。
            if self.isKeyWindow() && shortcut(event.keyCode(), event.modifierFlags()) == Some(Action::Save) {
                self.dispatch(event, Action::Save);
                true
            } else {
                // SAFETY: 将其余快捷键按原签名交由 NSPanel 处理。
                unsafe { msg_send![super(self), performKeyEquivalent: event] }
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if let Some(action) = shortcut(event.keyCode(), event.modifierFlags()) {
                self.dispatch(event, action);
            }
        }
    }
);

impl Panel {
    fn dispatch(&self, event: &NSEvent, action: Action) {
        if !event.isARepeat()
            && let Some(view) = self
                .contentView()
                .and_then(|v| v.downcast::<FrozenView>().ok())
        {
            view.handle(action);
        }
    }
}

pub fn create(mtm: MainThreadMarker, image: Frame) -> Result<Retained<Panel>, String> {
    // screens 首项为菜单栏所在的主显示器，mainScreen 可能跟随键盘焦点。
    let screen = NSScreen::screens(mtm)
        .firstObject()
        .ok_or("找不到主显示器")?;
    let frame = screen.frame();
    let pixels = screen.convertRectToBacking(frame).size;
    crate::check_dimensions(
        (
            pixels.width.round() as usize,
            pixels.height.round() as usize,
        ),
        (CGImage::width(Some(&image)), CGImage::height(Some(&image))),
    )?;
    let bounds = NSRect::new(NSPoint::ZERO, frame.size);
    let view = FrozenView::alloc(mtm).set_ivars(Frozen {
        image,
        selection: Cell::default(),
        export_error: RefCell::default(),
    });
    // SAFETY: 对两个子类调用对应父类的指定初始化方法，窗口生命周期由 Retained 管理。
    let view: Retained<FrozenView> = unsafe { msg_send![super(view), initWithFrame: bounds] };
    let panel = Panel::alloc(mtm).set_ivars(());
    let panel: Retained<Panel> = unsafe {
        msg_send![super(panel),
        initWithContentRect: frame, styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        backing: NSBackingStoreType::Buffered, defer: false]
    };
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
    panel.setHasShadow(false);
    panel.setBecomesKeyOnlyIfNeeded(false);
    panel.setHidesOnDeactivate(false);
    panel.setCollectionBehavior(
        Behavior::CanJoinAllSpaces
            | Behavior::FullScreenAuxiliary
            | Behavior::Stationary
            | Behavior::IgnoresCycle,
    );
    panel.setLevel(NSScreenSaverWindowLevel);
    panel.setContentView(Some(&view));
    Ok(panel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::{AnyThread, rc::autoreleasepool};
    use objc2_app_kit::{NSBitmapImageRep, NSDeviceRGBColorSpace};
    use objc2_foundation::NSData;
    use std::ptr::{NonNull, null_mut};

    const RED: [usize; 3] = [255, 0, 0];
    const GREEN: [usize; 3] = [0, 255, 0];
    const BLUE: [usize; 3] = [0, 0, 255];
    const YELLOW: [usize; 3] = [255, 255, 0];

    fn four_colors() -> Retained<NSBitmapImageRep> {
        // SAFETY: 传空指针让 AppKit 自行分配 10 × 8 的 RGBA 位图。
        let bitmap = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(), null_mut(), 10, 8, 8, 4, true, false, NSDeviceRGBColorSpace, 0, 0,
            )
        }.unwrap();
        for y in 0..8 {
            for x in 0..10 {
                let [r, g, b] = match (x < 5, y < 4) {
                    (true, true) => RED,
                    (false, true) => GREEN,
                    (true, false) => BLUE,
                    (false, false) => YELLOW,
                };
                let mut color = [r, g, b, 255];
                // SAFETY: 四个样本与 RGBA 位图匹配，坐标均在位图内。
                unsafe { bitmap.setPixel_atX_y(NonNull::from(&mut color).cast(), x, y) };
            }
        }
        bitmap
    }

    fn rgb(bitmap: &NSBitmapImageRep, x: isize, y: isize) -> [usize; 3] {
        assert!((0..bitmap.pixelsWide()).contains(&x));
        assert!((0..bitmap.pixelsHigh()).contains(&y));
        assert!((3..=4).contains(&bitmap.samplesPerPixel()));
        let mut samples = [0usize; 4];
        // SAFETY: 已核对宽高及每个像素的样本数。
        unsafe { bitmap.getPixel_atX_y(NonNull::from(&mut samples).cast(), x, y) };
        [samples[0], samples[1], samples[2]]
    }

    #[test]
    fn shortcuts_separate_copy_save_and_cancel() {
        let none = Modifiers::empty();
        assert_eq!(shortcut(0x24, none), Some(Action::Copy));
        assert_eq!(shortcut(0x4c, Modifiers::NumericPad), Some(Action::Copy));
        assert_eq!(shortcut(0x35, none), Some(Action::Cancel));
        assert_eq!(shortcut(0x01, Modifiers::Command), Some(Action::Save));
        assert_eq!(shortcut(0x01, none), None);
        assert_eq!(shortcut(0x01, Modifiers::Command | Modifiers::Shift), None);
        assert_eq!(shortcut(0x24, Modifiers::Command), None);
    }

    const REGION: PixelRect = PixelRect {
        x: 3,
        y: 1,
        width: 5,
        height: 5,
    };

    fn frozen(selection: Selection) -> Frozen {
        Frozen {
            image: four_colors().CGImage().unwrap().into(),
            selection: Cell::new(selection),
            export_error: RefCell::default(),
        }
    }

    #[test]
    fn empty_or_invalid_selection_never_invokes_export_destination() {
        autoreleasepool(|_| {
            let frame = frozen(Selection::Empty);
            let forbidden = |_: &export::Screenshot| panic!("不应触发复制或保存");
            assert_eq!(frame.export(forbidden), Ok(Outcome::KeepOpen));
            for pixels in [
                PixelRect { width: 0, ..REGION },
                PixelRect {
                    height: 0,
                    ..REGION
                },
                PixelRect {
                    x: usize::MAX,
                    ..REGION
                },
                PixelRect { y: 4, ..REGION },
            ] {
                frame.selection.set(Selection::Selected(pixels));
                assert!(frame.export(forbidden).is_err());
            }
        });
    }

    #[test]
    fn cancelled_or_failed_export_keeps_selection_editable_for_retry() {
        autoreleasepool(|_| {
            let frame = frozen(Selection::Drawing {
                anchor: Point::new(3., 1.),
                rect: Some(REGION),
            });
            assert_eq!(
                frame.export(|_| Ok(Outcome::KeepOpen)),
                Ok(Outcome::KeepOpen)
            );
            assert_eq!(frame.selection.get(), Selection::Selected(REGION));
            assert!(frame.export(|_| Err("写入失败".into())).is_err());
            assert_eq!(frame.selection.get(), Selection::Selected(REGION));

            let map = mapping(
                NSRect::new(NSPoint::ZERO, NSSize::new(10., 8.)),
                &frame.image,
            );
            let mut selection = frame.selection.get();
            selection.down(Point::new(5., 3.), map);
            selection.up(Point::new(6., 4.), map);
            assert_eq!(
                selection.pixels(),
                Some(PixelRect {
                    x: 4,
                    y: 2,
                    ..REGION
                })
            );
            selection.down(Point::new(9., 7.), map);
            selection.up(Point::new(10., 8.), map);
            frame.selection.set(selection);
            let result = frame.export(|shot| {
                assert_eq!((shot.width, shot.height), (6, 6));
                Ok(Outcome::Done)
            });
            assert_eq!(result, Ok(Outcome::Done));
        });
    }

    #[test]
    fn pasteboard_item_and_file_share_the_exact_cropped_png() {
        autoreleasepool(|_| {
            let frame = frozen(Selection::Selected(REGION));
            let result = frame.export(|shot| {
                // 只构造独立的内存对象，不打开或清空系统剪贴板。
                let item = clipboard::png_item(shot)?;
                assert_eq!(item.types().count(), 1);
                // SAFETY: AppKit 提供的全局 PNG 类型。
                let bytes = item
                    .dataForType(unsafe { objc2_app_kit::NSPasteboardTypePNG })
                    .unwrap();
                let path = std::env::temp_dir()
                    .join(format!("rust-snap-{}-export.png", std::process::id()));
                export::save_no_clobber(shot, &path)?;
                let file = std::fs::read(&path).unwrap();
                std::fs::remove_file(path).unwrap();
                assert_eq!(bytes.to_vec(), file);
                let png =
                    NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &bytes).unwrap();
                assert_eq!((png.pixelsWide(), png.pixelsHigh()), (5, 5));
                assert_eq!(rgb(&png, 0, 0), RED);
                assert_eq!(rgb(&png, 4, 4), YELLOW);
                Ok(Outcome::Done)
            });
            assert_eq!(result, Ok(Outcome::Done));
        });
    }

    #[test]
    fn mask_keeps_selection_and_darkens_only_the_exterior_by_forty_percent() {
        autoreleasepool(|_| {
            let bitmap = four_colors();
            let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap).unwrap();
            let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(10., 8.));
            let rect = Rect::between(Point::new(1., 1.), Point::new(9., 3.));
            draw_mask(&context.CGContext(), bounds, Some(rect));
            assert_eq!(rgb(&bitmap, 1, 1), RED);
            assert_eq!(rgb(&bitmap, 8, 2), GREEN);
            assert_eq!(rgb(&bitmap, 0, 1), [153, 0, 0]);
            assert_eq!(rgb(&bitmap, 9, 2), [0, 153, 0]);
            assert_eq!(rgb(&bitmap, 1, 6), [0, 0, 153]);
        });
    }

    #[test]
    fn moving_keeps_preview_label_and_decoded_crop_aligned() {
        autoreleasepool(|_| {
            let source = four_colors();
            let image = source.CGImage().unwrap();
            let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(8., 4.));
            let map = mapping(bounds, &image);
            let mut s = Selection::Empty;
            s.down(Point::new(2.5, 1.25), map);
            s.up(Point::new(6.1, 2.25), map);
            let center = Point::new(4.4, 1.75);
            s.down(center, map);
            for (target, x, y) in [
                (Point::new(0., 0.), 0, 0),
                (Point::new(8., 4.), 5, 5),
                (center, 3, 2),
            ] {
                s.drag(target, map);
                let pixels = s.pixels().unwrap();
                assert_eq!(
                    pixels,
                    PixelRect {
                        x,
                        y,
                        width: 5,
                        height: 3
                    }
                );
                let drawn = view_rect(bounds, map.logical_rect(pixels));
                assert_eq!(
                    drawn.origin,
                    NSPoint::new(x as f64 / 1.25, (5 - y) as f64 / 2.)
                );
                assert_eq!(drawn.size, NSSize::new(4., 1.5));
                assert_eq!(size_label(pixels), "5 × 3");

                let shot = export::crop(&image, pixels).unwrap();
                let png = NSBitmapImageRep::initWithData(
                    NSBitmapImageRep::alloc(),
                    &NSData::with_bytes(&shot.png),
                )
                .unwrap();
                assert_eq!((png.pixelsWide(), png.pixelsHigh()), (5, 3));
                for row in 0..3 {
                    for col in 0..5 {
                        assert_eq!(
                            rgb(&png, col, row),
                            rgb(&source, x as isize + col, y as isize + row)
                        );
                    }
                }
            }
            let last_preview = s.pixels();
            s.up(center, map);
            assert_eq!(s.pixels(), last_preview);
        });
    }

    #[test]
    fn appkit_drag_to_png_preserves_quadrants_and_exact_pixel_boundaries() {
        autoreleasepool(|_| {
            let bitmap = four_colors();
            let image = bitmap.CGImage().unwrap();
            let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(8., 4.));
            let map = mapping(bounds, &image);
            let mut selection = Selection::Empty;
            selection.down(logical_point(bounds, NSPoint::new(2.5, 3.25)), map);
            selection.up(logical_point(bounds, NSPoint::new(6.1, 1.25)), map);
            let pixels = selection.pixels().unwrap();
            let drawn = view_rect(bounds, map.logical_rect(pixels));
            assert_eq!(drawn.origin, NSPoint::new(2.4, 1.));
            assert_eq!(drawn.size, NSSize::new(4., 2.5));
            assert_eq!(size_label(pixels), "5 × 5");
            let shot = export::crop(&image, pixels).unwrap();
            assert!(shot.png.starts_with(b"\x89PNG\r\n\x1a\n"));
            let png = NSBitmapImageRep::initWithData(
                NSBitmapImageRep::alloc(),
                &NSData::with_bytes(&shot.png),
            )
            .unwrap();

            // 原图 [3, 8) × [1, 6)，竖分界在第 2 列后，横分界在第 3 行后。
            assert_eq!((png.pixelsWide(), png.pixelsHigh()), (5, 5));
            for (y, row) in [
                [RED, RED, GREEN, GREEN, GREEN],
                [RED, RED, GREEN, GREEN, GREEN],
                [RED, RED, GREEN, GREEN, GREEN],
                [BLUE, BLUE, YELLOW, YELLOW, YELLOW],
                [BLUE, BLUE, YELLOW, YELLOW, YELLOW],
            ]
            .iter()
            .enumerate()
            {
                for (x, expected) in row.iter().enumerate() {
                    assert_eq!(
                        rgb(&png, x as isize, y as isize),
                        *expected,
                        "PNG ({x}, {y})"
                    );
                }
            }
        });
    }
}
