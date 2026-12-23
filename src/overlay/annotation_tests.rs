//! 只使用人工测试图、离屏上下文、内存 NSPasteboardItem 和独立临时目录。
use super::{tests::rgb, *};
use crate::editor::annotation::Annotation;
use objc2::{AnyThread, rc::autoreleasepool};
use objc2_app_kit::{NSBitmapImageRep, NSDeviceRGBColorSpace, NSPasteboardTypePNG};
use objc2_foundation::NSData;

const CROP: PixelRect = PixelRect {
    x: 40,
    y: 30,
    width: 400,
    height: 300,
};
const RED: [usize; 3] = [255, 0, 0];

fn decode(bytes: &[u8]) -> Retained<NSBitmapImageRep> {
    NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &NSData::with_bytes(bytes)).unwrap()
}

fn fixture() -> Frozen {
    let bitmap = decode(include_bytes!("../../tests/fixtures/markers.png"));
    Frozen::new(bitmap.CGImage().unwrap().into())
}

fn preview(frame: &Frozen, bounds: NSRect) -> Retained<NSBitmapImageRep> {
    // 模拟 NSView 的 backing 变换，保留整个屏幕，包含选区偏移。
    // SAFETY: 由 AppKit 分配并管理 640 × 480 的 RGBA 缓冲区。
    let bitmap = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(), std::ptr::null_mut(), 640, 480, 8, 4, true, false, NSDeviceRGBColorSpace, 0, 0,
        )
    }.unwrap();
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap).unwrap();
    let cg = context.CGContext();
    CGContext::scale_ctm(
        Some(&cg),
        640. / bounds.size.width,
        480. / bounds.size.height,
    );
    frame.draw_content(&cg, bounds);
    bitmap
}

fn click(frame: &Frozen, map: PixelMapping, index: usize) -> Action {
    let r = frame.toolbar(map).unwrap().rect;
    let at = Point::new(
        r.left + (index as f64 + 0.5) * (r.right - r.left) / 5.,
        (r.top + r.bottom) / 2.,
    );
    assert_eq!(frame.pointer(Pointer::Down, at, map), None);
    frame.pointer(Pointer::Up, at, map).unwrap()
}

fn copy_bytes(frame: &Frozen) -> Vec<u8> {
    let mut bytes = vec![];
    frame
        .export(|shot| {
            let item = clipboard::png_item(shot)?;
            // SAFETY: 仅读取内存对象上的 AppKit PNG 类型。
            bytes = item
                .dataForType(unsafe { NSPasteboardTypePNG })
                .unwrap()
                .to_vec();
            Ok(Outcome::Done)
        })
        .unwrap();
    bytes
}

#[test]
fn off_center_markers_match_drag_preview_final_preview_copy_and_saved_png() {
    autoreleasepool(|_| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("markers.png");
        // 按 AppKit 左下原点给出鼠标坐标。每支箭头都从 (240,180) 指向独立的靶心。
        for (sx, sy, x, y) in [
            (2., 2., 80, 60),     // TL
            (1.25, 1.5, 400, 60), // TR
            (1., 1., 80, 300),    // BL
            (2., 2., 400, 300),   // BR
        ] {
            let frame = fixture();
            let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(640. / sx, 480. / sy));
            let map = mapping(bounds, &frame.image);
            let input = |kind, px: isize, py: isize| {
                let p = NSPoint::new(px as f64 / sx, (480 - py) as f64 / sy);
                assert_eq!(frame.pointer(kind, logical_point(bounds, p), map), None);
            };
            input(Pointer::Down, 40, 30);
            input(Pointer::Drag, 440, 330);
            assert!(frame.toolbar(map).is_none());
            input(Pointer::Up, 440, 330);
            assert_eq!(frame.selection.get(), Selection::Selected(CROP));
            assert_eq!(click(&frame, map, 0), Action::Arrow);
            frame.editor.borrow_mut().select_arrow();
            input(Pointer::Down, 240, 180);
            input(Pointer::Drag, x, y);
            assert!(frame.editor.borrow().annotations().is_empty());
            let dragging = preview(&frame, bounds);
            input(Pointer::Up, x, y);
            let finished = preview(&frame, bounds);
            let copied = decode(&copy_bytes(&frame));
            frame
                .export(|shot| {
                    assert_eq!(
                        export::save_selected(Some(&path), shot)?,
                        export::SaveResult::Saved
                    );
                    Ok(Outcome::Done)
                })
                .unwrap();
            let saved = decode(&std::fs::read(&path).unwrap());
            for png in [&copied, &saved] {
                assert_eq!((png.pixelsWide(), png.pixelsHigh()), (400, 300));
            }
            // 独立检查方向。尖端落在白色圆心，箭翼宽于箭杆，另一端没有箭翼。
            let (dx, dy) = ((240 - x).signum(), (180 - y).signum());
            // 对称采样像素中心，向左或向上时取整数边界前一格。
            let pixel = |u, v| {
                rgb(
                    &finished,
                    x + u * dx - isize::from(dx < 0),
                    y + v * dy - isize::from(dy < 0),
                )
            };
            assert_eq!(pixel(2, 2), RED);
            assert_eq!(pixel(-1, -1), [255; 3]);
            assert_eq!(pixel(9, 13), RED);
            assert_eq!(pixel(15, 5), RED);
            assert_ne!(pixel(160 - 9, 120 - 13), RED);
            assert_ne!(pixel(160 - 15, 120 - 5), RED);
            for row in 0..300 {
                for col in 0..400 {
                    let expected = rgb(&dragging, 40 + col, 30 + row);
                    assert_eq!(
                        rgb(&finished, 40 + col, 30 + row),
                        expected,
                        "松手 ({col},{row})"
                    );
                    assert_eq!(rgb(&copied, col, row), expected, "复制 ({col},{row})");
                    assert_eq!(rgb(&saved, col, row), expected, "保存 ({col},{row})");
                }
            }
        }
    });
}

fn canvas() -> (Frozen, NSRect, PixelMapping) {
    let frame = fixture();
    let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(640., 480.));
    let map = mapping(bounds, &frame.image);
    frame.selection.set(Selection::Selected(CROP));
    frame.editor.borrow_mut().select_arrow();
    (frame, bounds, map)
}

#[test]
fn undo_removes_only_the_last_arrow_then_restores_the_original_crop() {
    autoreleasepool(|_| {
        let (frame, bounds, map) = canvas();
        let clean = copy_bytes(&frame);
        let mut arrows = vec![];
        for y in [100., 160., 220.] {
            frame.pointer(Pointer::Down, Point::new(100., y), map);
            frame.pointer(Pointer::Up, Point::new(350., y), map);
            arrows.push(Annotation::Arrow {
                start: Point::new(60., y - 30.),
                end: Point::new(310., y - 30.),
            });
        }
        assert_eq!(frame.editor.borrow().annotations(), arrows);
        assert_eq!(click(&frame, map, 1), Action::Undo);
        frame.editor.borrow_mut().undo();
        assert_eq!(frame.editor.borrow().annotations(), &arrows[..2]);
        let two = decode(&copy_bytes(&frame));
        let visible = preview(&frame, bounds);
        for y in [100, 160, 220] {
            assert_eq!(rgb(&visible, 200, y), rgb(&two, 160, y - 30));
            assert_eq!(rgb(&two, 160, y - 30) == RED, y != 220);
        }
        for _ in 0..3 {
            frame.editor.borrow_mut().undo();
        }
        assert!(frame.editor.borrow().locked());
        assert!(frame.editor.borrow().annotations().is_empty());
        assert!(copy_bytes(&frame) == clean);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clean.png");
        std::fs::write(&path, b"replace me").unwrap();
        frame
            .export(|shot| {
                assert_eq!(
                    export::save_selected(Some(&path), shot)?,
                    export::SaveResult::Saved
                );
                Ok(Outcome::Done)
            })
            .unwrap();
        assert!(std::fs::read(path).unwrap() == clean);
    });
}

#[test]
fn locked_selection_ignores_outside_starts_and_short_drags_and_clips_arrow_wings() {
    autoreleasepool(|_| {
        let (frame, bounds, map) = canvas();
        for (start, end) in [
            (Point::new(39., 150.), Point::new(200., 150.)),
            (Point::new(130., 100.), Point::new(130., 100.)),
            (Point::new(130., 100.), Point::new(137., 101.)),
        ] {
            frame.pointer(Pointer::Down, start, map);
            frame.pointer(Pointer::Drag, end, map);
            assert!(frame.editor.borrow().preview().next().is_none());
            frame.pointer(Pointer::Up, end, map);
        }
        assert!(frame.editor.borrow().annotations().is_empty());
        let before = preview(&frame, bounds);
        // 从原左上控制点拖到右边界外，箭翼跨过顶边时也不能污染选区外的像素。
        frame.pointer(Pointer::Down, Point::new(40., 30.), map);
        frame.pointer(Pointer::Drag, Point::new(500., 31.), map);
        let dragging = preview(&frame, bounds);
        frame.pointer(Pointer::Up, Point::new(800., 31.), map);
        assert_eq!(frame.selection.get(), Selection::Selected(CROP));
        assert_eq!(
            frame.editor.borrow().annotations(),
            &[Annotation::Arrow {
                start: Point::new(0., 0.),
                end: Point::new(400., 1.)
            }]
        );
        let finished = preview(&frame, bounds);
        for bitmap in [&dragging, &finished] {
            assert_eq!(rgb(bitmap, 425, 34), RED);
            for x in 0..640 {
                assert_eq!(rgb(bitmap, x, 29), rgb(&before, x, 29));
            }
            assert_eq!(rgb(bitmap, 440, 31), rgb(&before, 440, 31));
        }
    });
}

#[test]
fn overlaid_toolbar_owns_press_drag_and_release_without_marking_or_moving() {
    autoreleasepool(|_| {
        let frame = fixture();
        let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(640., 480.));
        let map = mapping(bounds, &frame.image);
        let full = Selection::Selected(PixelRect {
            x: 0,
            y: 0,
            width: 640,
            height: 480,
        });
        frame.selection.set(full);
        for (index, action) in [
            Action::Arrow,
            Action::Undo,
            Action::Cancel,
            Action::Save,
            Action::Copy,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(click(&frame, map, index), action);
            if action == Action::Arrow {
                frame.editor.borrow_mut().select_arrow();
            }
        }
        let bar = frame.toolbar(map).unwrap().rect;
        let button = Point::new(bar.left + 20., bar.top + 10.);
        let outside = Point::new(100., 100.);
        assert_eq!(frame.pointer(Pointer::Down, button, map), None);
        assert_eq!(frame.pointer(Pointer::Drag, outside, map), None);
        assert_eq!(frame.pointer(Pointer::Up, outside, map), None);
        assert_eq!(frame.selection.get(), full);
        assert!(frame.editor.borrow().preview().next().is_none());
    });
}

#[test]
fn saving_during_drag_commits_preview_once_and_cancel_or_error_keeps_it_editable() {
    autoreleasepool(|_| {
        let (frame, _, map) = canvas();
        frame.pointer(Pointer::Down, Point::new(70., 110.), map);
        frame.pointer(Pointer::Drag, Point::new(190., 110.), map);
        let result = frame.export(|shot| {
            assert_eq!(rgb(&decode(&shot.png), 80, 80), RED);
            assert_eq!(
                export::save_selected(None, shot)?,
                export::SaveResult::Cancelled
            );
            Ok(Outcome::KeepOpen)
        });
        assert_eq!(result, Ok(Outcome::KeepOpen));
        frame.pointer(Pointer::Up, Point::new(200., 110.), map);
        assert!(frame.export(|_| Err("写入失败".into())).is_err());
        assert_eq!(frame.editor.borrow().annotations().len(), 1);
        frame.pointer(Pointer::Down, Point::new(70., 150.), map);
        frame.pointer(Pointer::Drag, Point::new(190., 150.), map);
        frame.editor.borrow_mut().undo();
        frame.pointer(Pointer::Up, Point::new(190., 150.), map);
        assert_eq!(frame.editor.borrow().annotations().len(), 1);
        assert_eq!(frame.selection.get(), Selection::Selected(CROP));
    });
}

#[test]
fn fractional_input_uses_rounded_crop_origin_and_final_mouse_up_position() {
    autoreleasepool(|_| {
        let frame = fixture();
        let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(320., 240.));
        let map = mapping(bounds, &frame.image);
        frame.pointer(Pointer::Down, Point::new(20.25, 15.75), map);
        frame.pointer(Pointer::Up, Point::new(220.5, 165.25), map);
        assert_eq!(
            frame.selection.get().pixels(),
            Some(PixelRect {
                x: 40,
                y: 31,
                width: 401,
                height: 300
            })
        );
        frame.editor.borrow_mut().select_arrow();
        frame.pointer(Pointer::Down, Point::new(28.125, 25.25), map);
        frame.pointer(Pointer::Drag, Point::new(80., 100.), map);
        frame.pointer(Pointer::Up, Point::new(130.25, 130.625), map);
        assert_eq!(
            frame.editor.borrow().annotations(),
            &[Annotation::Arrow {
                start: Point::new(16.25, 19.5),
                end: Point::new(220.5, 230.25)
            }]
        );
    });
}
