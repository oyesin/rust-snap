//! 只使用人工测试图、离屏上下文、内存 NSPasteboardItem 和独立临时目录。
use super::{tests::rgb, *};
use crate::editor::{
    Tool,
    annotation::{Annotation, Color, FontSize, LineWidth, MosaicSize, Redaction, StrokeStyle},
};
use objc2::{AnyThread, rc::autoreleasepool};
use objc2_app_kit::{NSBitmapImageRep, NSDeviceRGBColorSpace, NSPasteboardTypePNG};
use objc2_foundation::NSData;
use std::ptr::NonNull;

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
    Frozen::new(bitmap.CGImage().unwrap().into(), WindowSnapshot::default())
}

fn preview(frame: &Frozen, bounds: NSRect) -> Retained<NSBitmapImageRep> {
    // 模拟 NSView 的 backing 变换，保留整个屏幕，包含选区偏移。
    let bitmap = rgba_bitmap();
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap).unwrap();
    let cg = context.CGContext();
    CGContext::scale_ctm(
        Some(&cg),
        640. / bounds.size.width,
        480. / bounds.size.height,
    );
    frame.draw_content(&cg, bounds).unwrap();
    bitmap
}

fn rgba_bitmap() -> Retained<NSBitmapImageRep> {
    // SAFETY: 由 AppKit 分配并管理 640 × 480 的 RGBA 缓冲区。
    unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(), std::ptr::null_mut(), 640, 480, 8, 4, true, false, NSDeviceRGBColorSpace, 0, 0,
        )
    }.unwrap()
}

fn click(frame: &Frozen, map: PixelMapping, index: usize) -> Action {
    let r = frame.toolbar(map).unwrap().buttons()[index].rect;
    let at = Point::new((r.left + r.right) / 2., (r.top + r.bottom) / 2.);
    assert_eq!(frame.pointer(Pointer::Down, at, map), None);
    frame.pointer(Pointer::Up, at, map).unwrap()
}

fn edit(frame: &Frozen, map: PixelMapping, action: Action) {
    let index = frame
        .toolbar(map)
        .unwrap()
        .buttons()
        .iter()
        .position(|b| b.action == action)
        .unwrap();
    let clicked = click(frame, map, index);
    assert_eq!(clicked, action);
    assert_eq!(
        frame.perform(
            clicked,
            |_| panic!("不应复制"),
            |_| panic!("不应保存"),
            |_, _| panic!("不应钉图")
        ),
        Ok(Outcome::KeepOpen)
    );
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
        // 模拟位于主屏四侧的屏幕。每支箭头都从 (240,180) 指向独立的靶心。
        for (origin, sx, sy, x, y) in [
            (NSPoint::new(-320., 50.), 2., 2., 80, 60),    // TL
            (NSPoint::new(1728., 0.), 1.25, 1.5, 400, 60), // TR
            (NSPoint::new(-80., 1117.), 1., 1., 80, 300),  // BL
            (NSPoint::new(0., -240.), 2., 2., 400, 300),   // BR
        ] {
            let frame = fixture();
            let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(640. / sx, 480. / sy));
            let screen = NSRect::new(origin, bounds.size);
            let map = mapping(bounds, &frame.image);
            let input = |kind, px: isize, py: isize| {
                let global =
                    NSPoint::new(origin.x + px as f64 / sx, origin.y + (480 - py) as f64 / sy);
                assert_eq!(
                    frame.pointer(kind, logical_point(screen, global), map),
                    None
                );
            };
            input(Pointer::Down, 40, 30);
            input(Pointer::Drag, 440, 330);
            assert!(frame.toolbar(map).is_none());
            input(Pointer::Up, 440, 330);
            assert_eq!(frame.selection.get(), Selection::Selected(CROP));
            edit(&frame, map, Action::Tool(Tool::Arrow));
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
            assert_same_pixels(&dragging, &finished, &copied, &saved);
        }
    });
}

fn assert_same_pixels(
    dragging: &NSBitmapImageRep,
    finished: &NSBitmapImageRep,
    copied: &NSBitmapImageRep,
    saved: &NSBitmapImageRep,
) {
    for row in 0..300 {
        for col in 0..400 {
            let expected = rgb(dragging, 40 + col, 30 + row);
            assert_eq!(
                rgb(finished, 40 + col, 30 + row),
                expected,
                "松手 ({col},{row})"
            );
            assert_eq!(rgb(copied, col, row), expected, "复制 ({col},{row})");
            assert_eq!(rgb(saved, col, row), expected, "保存 ({col},{row})");
        }
    }
}

fn canvas() -> (Frozen, NSRect, PixelMapping) {
    let frame = fixture();
    let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(640., 480.));
    let map = mapping(bounds, &frame.image);
    frame.selection.set(Selection::Selected(CROP));
    frame.editor.borrow_mut().select_tool(Tool::Arrow);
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
                style: StrokeStyle::default(),
                start: Point::new(60., y - 30.),
                end: Point::new(310., y - 30.),
            });
        }
        assert_eq!(frame.editor.borrow().annotations(), arrows);
        edit(&frame, map, Action::Undo);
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
                style: StrokeStyle::default(),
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
            Action::Tool(Tool::Arrow),
            Action::Tool(Tool::Rectangle),
            Action::Tool(Tool::Ellipse),
            Action::Tool(Tool::Freehand),
            Action::Tool(Tool::Text),
            Action::Tool(Tool::Mosaic),
            Action::Tool(Tool::Blackout),
            Action::Color(Color::Red),
            Action::Color(Color::Yellow),
            Action::Color(Color::Green),
            Action::Color(Color::Blue),
            Action::Color(Color::White),
            Action::Color(Color::Black),
            Action::Width(LineWidth::Thin),
            Action::Width(LineWidth::Medium),
            Action::Width(LineWidth::Thick),
            Action::Undo,
            Action::Redo,
            Action::Cancel,
            Action::Pin,
            Action::Save,
            Action::Copy,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(click(&frame, map, index), action);
            if action == Action::Tool(Tool::Arrow) {
                frame.editor.borrow_mut().select_tool(Tool::Arrow);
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
        frame.editor.borrow_mut().select_tool(Tool::Arrow);
        frame.pointer(Pointer::Down, Point::new(28.125, 25.25), map);
        frame.pointer(Pointer::Drag, Point::new(80., 100.), map);
        frame.pointer(Pointer::Up, Point::new(130.25, 130.625), map);
        assert_eq!(
            frame.editor.borrow().annotations(),
            &[Annotation::Arrow {
                style: StrokeStyle::default(),
                start: Point::new(16.25, 19.5),
                end: Point::new(220.5, 230.25)
            }]
        );
    });
}

#[test]
fn outline_drag_in_all_four_directions_normalizes_local_pixel_bounds() {
    autoreleasepool(|_| {
        let frame = fixture();
        frame.selection.set(Selection::Selected(CROP));
        let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(512., 320.));
        let map = mapping(bounds, &frame.image);
        let area = Rect {
            left: 20.,
            top: 30.,
            right: 260.,
            bottom: 210.,
        };
        let style = StrokeStyle::default();
        for (tool, expected) in [
            (
                Tool::Rectangle,
                Annotation::Rectangle {
                    bounds: area,
                    style,
                },
            ),
            (
                Tool::Ellipse,
                Annotation::Ellipse {
                    bounds: area,
                    style,
                },
            ),
        ] {
            edit(&frame, map, Action::Tool(tool));
            // 对应原图 (60,60) 到 (300,240)，X 和 Y 比例分别为 1.25 和 1.5。
            for (x, y) in [(48., 40.), (240., 40.), (48., 160.), (240., 160.)] {
                let start = Point::new(x, y);
                let end = Point::new(288. - x, 200. - y);
                frame.pointer(Pointer::Down, start, map);
                frame.pointer(Pointer::Drag, end, map);
                assert_eq!(
                    frame.editor.borrow().preview().collect::<Vec<_>>(),
                    [&expected]
                );
                assert!(frame.editor.borrow().annotations().is_empty());
                frame.pointer(Pointer::Up, end, map);
                assert_eq!(
                    frame.editor.borrow().annotations(),
                    std::slice::from_ref(&expected)
                );
                assert_eq!(frame.selection.get(), Selection::Selected(CROP));
                edit(&frame, map, Action::Undo);
            }
        }
    });
}

#[test]
fn mixed_styles_match_retina_drag_preview_copy_and_saved_png() {
    autoreleasepool(|_| {
        let frame = fixture();
        frame.selection.set(Selection::Selected(CROP));
        let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(320., 240.));
        let map = mapping(bounds, &frame.image);
        let original = decode(&copy_bytes(&frame));
        let choose = |action| edit(&frame, map, action);
        let input = |event, x: f64, y: f64| {
            let at = Point::new((40. + x) / 2., (30. + y) / 2.);
            assert_eq!(frame.pointer(event, at, map), None);
        };
        choose(Action::Color(Color::Red));
        choose(Action::Width(LineWidth::Thin));
        assert!(!frame.editor.borrow().locked());
        choose(Action::Tool(Tool::Arrow));
        input(Pointer::Down, 30., 60.);
        input(Pointer::Up, 310., 60.);
        choose(Action::Tool(Tool::Rectangle));
        choose(Action::Color(Color::Blue));
        choose(Action::Width(LineWidth::Thick));
        input(Pointer::Down, 160., 240.);
        input(Pointer::Drag, 40., 110.);
        let rectangle = preview(&frame, bounds);
        assert_eq!(rgb(&rectangle, 140, 140), [0, 0, 255]);
        input(Pointer::Up, 40., 110.);
        choose(Action::Color(Color::Green));
        choose(Action::Width(LineWidth::Medium));
        choose(Action::Tool(Tool::Ellipse));
        input(Pointer::Down, 200., 240.5);
        input(Pointer::Drag, 360., 110.5);
        let dragging = preview(&frame, bounds);
        input(Pointer::Up, 360., 110.5);
        choose(Action::Color(Color::Black));
        choose(Action::Width(LineWidth::Thin));
        let finished = preview(&frame, bounds);
        let copied = decode(&copy_bytes(&frame));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mixed.png");
        frame
            .export(|shot| {
                export::save_selected(Some(&path), shot)?;
                Ok(Outcome::Done)
            })
            .unwrap();
        let saved = decode(&std::fs::read(path).unwrap());
        for png in [&copied, &saved] {
            assert_eq!((png.pixelsWide(), png.pixelsHigh()), (400, 300));
        }
        // 横截面严格检查笔画内外两侧。奇数线宽的中心落在半像素上。
        for (x, span, color) in [
            (100, 59..61, RED),
            (100, 106..114, [0, 0, 255]),
            (280, 108..113, [0, 255, 0]),
        ] {
            for y in span.start - 1..=span.end {
                let expected = if span.contains(&y) {
                    color
                } else {
                    rgb(&original, x, y)
                };
                let actual = rgb(&copied, x, y);
                // 椭圆在顶点附近仍有少量抗锯齿覆盖。下方预览和 PNG 的比较不设容差。
                if x == 280 && (y == span.start || y == span.end) {
                    assert!(
                        actual
                            .into_iter()
                            .zip(expected)
                            .all(|(a, b)| a.abs_diff(b) <= 3)
                    );
                } else {
                    assert_eq!(actual, expected, "({x},{y})");
                }
            }
        }
        for (x, y) in [(100, 175), (280, 175), (200, 110)] {
            assert_eq!(rgb(&copied, x, y), rgb(&original, x, y));
        }
        assert_same_pixels(&dragging, &finished, &copied, &saved);
    });
}

#[test]
fn mixed_history_restores_order_and_styles_until_a_new_commit() {
    autoreleasepool(|_| {
        let (frame, _, map) = canvas();
        let choose = |action| edit(&frame, map, action);
        let begin = |end| {
            frame.pointer(Pointer::Down, Point::new(80., 90.), map);
            frame.pointer(Pointer::Drag, end, map);
        };
        let end = Point::new(300., 240.);
        for (tool, color, width) in [
            (Tool::Arrow, Color::Red, LineWidth::Thin),
            (Tool::Rectangle, Color::Blue, LineWidth::Thick),
            (Tool::Ellipse, Color::Green, LineWidth::Medium),
        ] {
            choose(Action::Tool(tool));
            choose(Action::Color(color));
            choose(Action::Width(width));
            begin(end);
            frame.pointer(Pointer::Up, end, map);
        }
        let history = frame.editor.borrow().annotations().to_vec();
        assert_eq!(history.len(), 3);
        let full = copy_bytes(&frame);
        for count in (0..3).rev() {
            choose(Action::Undo);
            assert_eq!(frame.editor.borrow().annotations(), &history[..count]);
        }
        assert!(!frame.editor.borrow().can_undo());
        assert!(frame.editor.borrow().locked());
        choose(Action::Undo);
        choose(Action::Color(Color::Yellow));
        choose(Action::Width(LineWidth::Thick));
        for count in 1..=3 {
            assert!(frame.editor.borrow().can_redo());
            choose(Action::Redo);
            assert_eq!(frame.editor.borrow().annotations(), &history[..count]);
        }
        assert!(!frame.editor.borrow().can_redo());
        assert!(copy_bytes(&frame) == full);

        choose(Action::Undo);
        choose(Action::Undo);
        // 无面积拖动、放弃草稿、导出已有内容都不应清除重做记录。
        for flat in [Point::new(80., 200.), Point::new(200., 90.)] {
            begin(flat);
            frame.pointer(Pointer::Up, flat, map);
        }
        begin(end);
        frame.editor.borrow_mut().undo();
        frame.pointer(Pointer::Up, end, map);
        let _ = copy_bytes(&frame);
        assert_eq!(frame.editor.borrow().annotations(), &history[..1]);
        assert!(frame.editor.borrow().can_redo());
        begin(end);
        frame.pointer(Pointer::Up, end, map);
        choose(Action::Redo);
        let editor = frame.editor.borrow();
        assert!(!editor.can_redo());
        assert_eq!(editor.annotations().len(), 2);
        assert_eq!(editor.annotations()[0], history[0]);
        assert_eq!(
            editor.annotations()[1],
            Annotation::Ellipse {
                bounds: Rect::between(Point::new(40., 60.), Point::new(260., 210.)),
                style: StrokeStyle {
                    color: Color::Yellow,
                    width: LineWidth::Thick
                },
            }
        );
    });
}

#[test]
fn outlines_clip_at_every_selection_edge_without_filling_the_center() {
    autoreleasepool(|_| {
        for tool in [Tool::Rectangle, Tool::Ellipse] {
            let (frame, bounds, map) = canvas();
            edit(&frame, map, Action::Tool(tool));
            edit(&frame, map, Action::Width(LineWidth::Thick));
            let clean = preview(&frame, bounds);
            frame.pointer(Pointer::Down, Point::new(40., 30.), map);
            frame.pointer(Pointer::Drag, Point::new(520., 410.), map);
            let dragging = preview(&frame, bounds);
            frame.pointer(Pointer::Up, Point::new(520., 410.), map);
            let png = decode(&copy_bytes(&frame));
            assert_eq!((png.pixelsWide(), png.pixelsHigh()), (400, 300));
            for (x, y) in [(0, 150), (399, 150), (200, 0), (200, 299)] {
                assert_eq!(rgb(&dragging, 40 + x, 30 + y), RED);
                assert_eq!(rgb(&png, x, y), RED);
            }
            assert_eq!(rgb(&png, 200, 150), rgb(&clean, 240, 180));
            for x in 35..445 {
                for y in [29, 330] {
                    assert_eq!(rgb(&dragging, x, y), rgb(&clean, x, y));
                }
            }
            for y in 25..335 {
                for x in [39, 440] {
                    assert_eq!(rgb(&dragging, x, y), rgb(&clean, x, y));
                }
            }
        }
    });
}

#[test]
fn palette_exports_all_six_colors_on_the_same_canvas() {
    autoreleasepool(|_| {
        let (frame, _, map) = canvas();
        let palette = [
            (Color::Red, RED),
            (Color::Yellow, [255, 255, 0]),
            (Color::Green, [0, 255, 0]),
            (Color::Blue, [0, 0, 255]),
            (Color::White, [255; 3]),
            (Color::Black, [0; 3]),
        ];
        for (i, (color, _)) in palette.iter().enumerate() {
            edit(&frame, map, Action::Color(*color));
            let y = 70. + 40. * i as f64;
            frame.pointer(Pointer::Down, Point::new(80., y), map);
            frame.pointer(Pointer::Up, Point::new(400., y), map);
        }
        let png = decode(&copy_bytes(&frame));
        for (i, (_, color)) in palette.into_iter().enumerate() {
            assert_eq!(rgb(&png, 160, 40 + 40 * i as isize), color);
        }
    });
}

#[test]
fn toolbar_swatches_draw_at_their_click_targets() {
    autoreleasepool(|_| {
        let (frame, _, _) = canvas();
        for scale in [1., 2.] {
            let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(640. / scale, 480. / scale));
            let bar = frame.toolbar(mapping(bounds, &frame.image)).unwrap();
            let bitmap = preview(&frame, bounds);
            let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap).unwrap();
            let cg = context.CGContext();
            CGContext::scale_ctm(Some(&cg), scale, scale);
            let previous = NSGraphicsContext::currentContext();
            NSGraphicsContext::setCurrentContext(Some(&context));
            bar.draw(
                &cg,
                |r| view_rect(bounds, r),
                &frame.editor.borrow(),
                None,
                None,
            );
            NSGraphicsContext::setCurrentContext(previous.as_deref());
            for button in bar.buttons() {
                if let Action::Color(color) = button.action {
                    let r = button.rect;
                    let at = Point::new((r.left + r.right) / 2., (r.top + r.bottom) / 2.);
                    let (red, green, blue) = color.rgb();
                    assert_eq!(bar.hit(at), Some(button.action));
                    assert_eq!(
                        rgb(&bitmap, (at.x * scale) as isize, (at.y * scale) as isize),
                        [red, green, blue].map(|channel| (channel * 255.) as usize)
                    );
                }
            }
        }
    });
}

#[test]
fn text_toolbar_keeps_enter_save_and_history_isolated_until_cancelled() {
    autoreleasepool(|_| {
        let (frame, _, map) = canvas();
        edit(&frame, map, Action::Tool(Tool::Text));
        frame.pointer(Pointer::Down, Point::new(30., 33.), map);
        assert_eq!(frame.editor.borrow().text_position(), None);
        frame.pointer(Pointer::Down, Point::new(100., 64.), map);
        frame.pointer(Pointer::Up, Point::new(120., 120.), map);
        edit(&frame, map, Action::FontSize(FontSize::Small));
        edit(&frame, map, Action::Color(Color::Yellow));
        for action in [
            Action::Copy,
            Action::Save,
            Action::Pin,
            Action::Undo,
            Action::Redo,
            Action::Cancel,
        ] {
            assert_eq!(
                frame.perform(action, |_| panic!(), |_| panic!(), |_, _| panic!()),
                Ok(Outcome::KeepOpen)
            );
            assert_eq!(
                frame.editor.borrow().text_position(),
                Some(Point::new(60., 34.))
            );
        }
        edit(&frame, map, Action::CancelText);
        assert!(frame.editor.borrow().annotations().is_empty());
        assert_eq!(
            frame.perform(Action::Cancel, |_| panic!(), |_| panic!(), |_, _| panic!()),
            Ok(Outcome::Done)
        );
    });
}

#[test]
fn freehand_sparse_and_dense_points_have_round_caps_no_breaks_and_clip() {
    autoreleasepool(|_| {
        let (frame, bounds, map) = canvas();
        edit(&frame, map, Action::Tool(Tool::Freehand));
        edit(&frame, map, Action::Width(LineWidth::Thick));
        let clean = preview(&frame, bounds);
        frame.pointer(Pointer::Down, Point::new(80., 100.), map);
        frame.pointer(Pointer::Up, Point::new(80., 100.), map);
        frame.pointer(Pointer::Down, Point::new(80., 150.), map);
        for x in 0..=500 {
            frame.pointer(Pointer::Drag, Point::new(80. + x as f64 / 5., 150.), map);
        }
        for (x, y) in [(310., 150.), (310., 240.), (600., 240.)] {
            frame.pointer(Pointer::Drag, Point::new(x, y), map);
        }
        let dragging = preview(&frame, bounds);
        assert_eq!(frame.editor.borrow().annotations().len(), 1);
        frame.pointer(Pointer::Up, Point::new(600., 240.), map);
        let finished = preview(&frame, bounds);
        let copied = decode(&copy_bytes(&frame));
        assert_eq!(rgb(&finished, 80, 100), RED);
        assert_eq!(rgb(&finished, 77, 149), RED);
        assert_ne!(rgb(&finished, 76, 146), RED);
        assert_eq!(rgb(&finished, 311, 148), RED);
        assert_ne!(rgb(&finished, 313, 146), RED);
        for (x, y) in (80..310)
            .map(|x| (x, 150))
            .chain((150..240).map(|y| (310, y)))
            .chain((310..440).map(|x| (x, 240)))
        {
            assert_eq!(rgb(&dragging, x, y), RED);
            assert_eq!(rgb(&finished, x, y), RED);
            assert_eq!(rgb(&copied, x - 40, y - 30), RED);
        }
        assert_eq!(rgb(&finished, 440, 240), rgb(&clean, 440, 240));
        edit(&frame, map, Action::Undo);
        assert_eq!(frame.editor.borrow().annotations().len(), 1);
        edit(&frame, map, Action::Redo);
        assert_eq!(frame.editor.borrow().annotations().len(), 2);
    });
}

#[test]
fn textkit_mixed_lines_match_retina_preview_copy_and_file_and_clip() {
    autoreleasepool(|_| {
        let (frame, _, _) = canvas();
        let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(320., 240.));
        let map = mapping(bounds, &frame.image);
        let screen = NSRect::new(NSPoint::new(-320., -240.), bounds.size);
        let before = preview(&frame, bounds);
        edit(&frame, map, Action::Tool(Tool::Text));
        for (x, y, size, color, content) in [
            (
                10.,
                10.,
                FontSize::Small,
                Color::Red,
                "Rust 截图工具 3840×2160\n第二行 ABC",
            ),
            (10., 110., FontSize::Medium, Color::Blue, "Rust 截图工具"),
            (10., 170., FontSize::Large, Color::Green, "Rust 截图工具"),
            (372., 269., FontSize::Large, Color::Red, "截图\n越界"),
        ] {
            let global = NSPoint::new(
                screen.origin.x + (40. + x) / 2.,
                screen.origin.y + screen.size.height - (30. + y) / 2.,
            );
            frame.pointer(Pointer::Down, logical_point(screen, global), map);
            edit(&frame, map, Action::FontSize(size));
            edit(&frame, map, Action::Color(color));
            frame.editor.borrow_mut().end_text(Some(content.into()));
        }
        let finished = preview(&frame, bounds);
        let copied = decode(&copy_bytes(&frame));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("text.png");
        frame
            .export(|shot| {
                export::save_selected(Some(&path), shot)?;
                Ok(Outcome::Done)
            })
            .unwrap();
        let saved = decode(&std::fs::read(path).unwrap());
        for (x1, x2, y1, y2, color) in [
            (10, 62, 10, 42, RED),
            (70, 150, 10, 42, RED),
            (175, 300, 10, 42, RED),
            (10, 110, 44, 82, RED),
            (10, 180, 110, 160, [0, 0, 255]),
            (10, 230, 170, 240, [0, 255, 0]),
            (372, 400, 269, 300, RED),
        ] {
            let count = (y1..y2)
                .flat_map(|y| (x1..x2).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    rgb(&copied, x, y) == color && rgb(&before, x + 40, y + 30) != color
                })
                .count();
            assert!(count > 15, "缺少字形 ({x1},{y1})，着色像素 {count}");
        }
        for x in 40..520 {
            assert_eq!(rgb(&finished, x, 335), rgb(&before, x, 335));
        }
        for y in 30..390 {
            assert_eq!(rgb(&finished, 445, y), rgb(&before, 445, y));
        }
        let one_x = preview(&frame, NSRect::new(NSPoint::ZERO, NSSize::new(640., 480.)));
        assert_same_pixels(&one_x, &finished, &copied, &saved);
    });
}

#[test]
fn freehand_waits_for_mouse_up_and_restores_whole_curve_after_redo() {
    autoreleasepool(|_| {
        let (frame, _, map) = canvas();
        edit(&frame, map, Action::Tool(Tool::Freehand));
        edit(&frame, map, Action::Color(Color::Blue));
        let point = |x: f64| Point::new(x, 150. + 60. * (x / 50.).sin());
        frame.pointer(Pointer::Down, point(39.), map);
        frame.pointer(Pointer::Up, point(100.), map);
        assert!(frame.editor.borrow().annotations().is_empty());
        let clean = copy_bytes(&frame);
        frame.pointer(Pointer::Down, point(50.), map);
        for x in (51..200).chain((200..420).step_by(40)) {
            frame.pointer(Pointer::Drag, point(x as f64), map);
        }
        for action in [Action::Copy, Action::Save, Action::Pin] {
            assert_eq!(
                frame.perform(action, |_| panic!(), |_| panic!(), |_, _| panic!()),
                Ok(Outcome::KeepOpen)
            );
        }
        assert!(frame.editor.borrow().annotations().is_empty());
        frame.pointer(Pointer::Up, point(430.), map);
        let curve = copy_bytes(&frame);
        let image = decode(&curve);
        for x in 50..430 {
            let y = point(x as f64).y as isize;
            assert!(
                (y - 7..=y + 7).any(|i| rgb(&image, x - 40, i - 30) == [0, 0, 255]),
                "断线 x={x}"
            );
        }
        edit(&frame, map, Action::Undo);
        assert!(copy_bytes(&frame) == clean);
        edit(&frame, map, Action::Redo);
        assert!(copy_bytes(&frame) == curve);
    });
}

const ODD_CROP: PixelRect = PixelRect {
    x: 539,
    y: 403,
    width: 101,
    height: 77,
};
const MOSAIC_AREA: PixelRect = PixelRect {
    x: 3,
    y: 5,
    width: 98,
    height: 72,
};

fn redaction_canvas(translucent: bool, sx: f64, sy: f64) -> (Frozen, NSRect, PixelMapping) {
    let bitmap = rgba_bitmap();
    let fake_pin = [
        "111 111 101",
        "101 010 111",
        "111 010 111",
        "100 010 111",
        "100 111 101",
    ];
    for y in 0..480 {
        for x in 0..640 {
            let (u, v) = (x - ODD_CROP.x as isize, y - ODD_CROP.y as isize);
            let mut pixel: [usize; 4] = if (3..36).contains(&u)
                && (6..21).contains(&v)
                && fake_pin[((v - 6) / 3) as usize].as_bytes()[((u - 3) / 3) as usize] == b'1'
            {
                if translucent {
                    [0, 0, 0, 127]
                } else {
                    [0, 0, 0, 255]
                }
            } else if (u.div_euclid(3) + v.div_euclid(3)) % 2 == 0 {
                [240, 230, 220, 255]
            } else if u < 51 {
                [56, 112, 168, 255]
            } else if v < 37 {
                [180, 28, 60, 255]
            } else {
                [40, 150, 60, 255]
            };
            // SAFETY: 坐标和四个颜色样本均与 RGBA 位图匹配。
            unsafe { bitmap.setPixel_atX_y(NonNull::from(&mut pixel).cast(), x, y) };
        }
    }
    let frame = Frozen::new(bitmap.CGImage().unwrap().into(), WindowSnapshot::default());
    frame.selection.set(Selection::Selected(ODD_CROP));
    let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(640. / sx, 480. / sy));
    let map = mapping(bounds, &frame.image);
    (frame, bounds, map)
}

fn redaction_pointer(frame: &Frozen, map: PixelMapping, event: Pointer, x: f64, y: f64) {
    let point = Point::new(
        (ODD_CROP.x as f64 + x) * map.overlay.width / map.image.0 as f64,
        (ODD_CROP.y as f64 + y) * map.overlay.height / map.image.1 as f64,
    );
    assert_eq!(frame.pointer(event, point, map), None);
}

fn rgba(bitmap: &NSBitmapImageRep, x: isize, y: isize) -> [usize; 4] {
    assert!((0..bitmap.pixelsWide()).contains(&x));
    assert!((0..bitmap.pixelsHigh()).contains(&y));
    assert!((3..=4).contains(&bitmap.samplesPerPixel()));
    let mut pixel = [255; 4];
    // SAFETY: 缓冲区可容纳四个样本，坐标在位图内。
    unsafe { bitmap.getPixel_atX_y(NonNull::from(&mut pixel).cast(), x, y) };
    pixel
}

fn reference_mosaic(
    pixel: impl Fn(usize, usize) -> [usize; 4],
    area: PixelRect,
    step: usize,
    x: usize,
    y: usize,
) -> [usize; 4] {
    let right = area.x + area.width;
    let bottom = area.y + area.height;
    if !(area.x..right).contains(&x) || !(area.y..bottom).contains(&y) {
        return pixel(x, y);
    }
    let left = x - (x - area.x) % step;
    let top = y - (y - area.y) % step;
    let mut sum = [0; 4];
    let mut count = 0;
    for py in top..(top + step).min(bottom) {
        for px in left..(left + step).min(right) {
            count += 1;
            for (total, channel) in sum.iter_mut().zip(pixel(px, py)) {
                *total += channel;
            }
        }
    }
    sum.map(|total| (total + count / 2) / count)
}

#[test]
fn redaction_mosaic_strengths_match_block_averages_preview_and_export() {
    autoreleasepool(|_| {
        let dir = tempfile::tempdir().unwrap();
        let (frame, bounds, map) = redaction_canvas(false, 1.25, 1.5);
        let clean = copy_bytes(&frame);
        let original = decode(&clean);
        let mut source_pixels = Vec::new();
        for y in 0..77 {
            for x in 0..101 {
                source_pixels.push(rgba(&original, x, y));
            }
        }
        let before = preview(&frame, bounds);
        edit(&frame, map, Action::Tool(Tool::Mosaic));
        let mut outputs = Vec::new();
        for (size, step) in [
            (MosaicSize::Small, 8),
            (MosaicSize::Medium, 16),
            (MosaicSize::Large, 32),
        ] {
            edit(&frame, map, Action::MosaicSize(size));
            // 从右下向左上拖，包含不满整块的右边和底边。
            redaction_pointer(&frame, map, Pointer::Down, 100.75, 76.75);
            redaction_pointer(&frame, map, Pointer::Drag, 23.25, 25.25);
            assert_ne!(
                rgba(&preview(&frame, bounds), 569, 433),
                rgba(&before, 569, 433)
            );
            redaction_pointer(&frame, map, Pointer::Drag, 33.25, 35.25);
            assert_eq!(
                rgba(&preview(&frame, bounds), 569, 433),
                rgba(&before, 569, 433)
            );
            redaction_pointer(&frame, map, Pointer::Drag, 3.25, 5.25);
            let dragging = preview(&frame, bounds);
            assert!(frame.editor.borrow().annotations().is_empty());
            for action in [Action::Copy, Action::Save, Action::Pin] {
                assert_eq!(
                    frame.perform(action, |_| panic!(), |_| panic!(), |_, _| panic!()),
                    Ok(Outcome::KeepOpen)
                );
            }
            redaction_pointer(&frame, map, Pointer::Up, 3.25, 5.25);
            assert_eq!(
                frame.editor.borrow().annotations(),
                &[Annotation::Redaction {
                    bounds: MOSAIC_AREA,
                    effect: Redaction::Mosaic(size),
                }]
            );
            let finished = preview(&frame, bounds);
            let pasted = copy_bytes(&frame);
            let copied = decode(&pasted);
            let path = dir.path().join(format!("{step}.png"));
            frame
                .export(|shot| {
                    export::save_selected(Some(&path), shot)?;
                    Ok(Outcome::Done)
                })
                .unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), pasted);
            assert_eq!((copied.pixelsWide(), copied.pixelsHigh()), (101, 77));

            for y in 0..ODD_CROP.height {
                for x in 0..ODD_CROP.width {
                    let expected = reference_mosaic(
                        |x, y| source_pixels[y * 101 + x],
                        MOSAIC_AREA,
                        step,
                        x,
                        y,
                    );
                    assert_eq!(
                        rgba(&copied, x as isize, y as isize),
                        expected,
                        "PNG ({x}, {y})"
                    );
                    for view in [&dragging, &finished] {
                        assert_eq!(
                            rgba(view, (ODD_CROP.x + x) as isize, (ODD_CROP.y + y) as isize),
                            expected,
                            "preview ({x}, {y})"
                        );
                    }
                }
            }
            assert_eq!(rgba(&dragging, 538, 430), rgba(&before, 538, 430));
            assert_eq!(rgba(&dragging, 570, 402), rgba(&before, 570, 402));

            let other = if size == MosaicSize::Large {
                MosaicSize::Small
            } else {
                MosaicSize::Large
            };
            edit(&frame, map, Action::MosaicSize(other));
            assert_eq!(copy_bytes(&frame), pasted);
            edit(&frame, map, Action::Undo);
            assert_eq!(copy_bytes(&frame), clean);
            edit(&frame, map, Action::Redo);
            assert_eq!(copy_bytes(&frame), pasted);
            edit(&frame, map, Action::Undo);
            outputs.push(pasted);
        }
        assert_ne!(outputs[0], outputs[1]);
        assert_ne!(outputs[1], outputs[2]);
        assert_ne!(outputs[0], outputs[2]);
    });
}

#[test]
fn redaction_blackout_is_opaque_and_exact_inside_multiple_regions() {
    autoreleasepool(|_| {
        let (frame, bounds, map) = redaction_canvas(true, 2., 2.);
        let clean = copy_bytes(&frame);
        let original = decode(&clean);
        assert_eq!(rgba(&original, 4, 7), [0, 0, 0, 127]);
        edit(&frame, map, Action::Tool(Tool::Blackout));
        redaction_pointer(&frame, map, Pointer::Down, -1., 7.);
        redaction_pointer(&frame, map, Pointer::Up, 8., 18.);
        assert!(frame.editor.borrow().annotations().is_empty());
        redaction_pointer(&frame, map, Pointer::Down, 2.5, 5.5);
        redaction_pointer(&frame, map, Pointer::Drag, 29.25, 21.25);
        let first_preview = preview(&frame, bounds);
        assert_eq!(rgba(&first_preview, 543, 410), [0, 0, 0, 255]);
        redaction_pointer(&frame, map, Pointer::Up, 29.25, 21.25);
        let first = copy_bytes(&frame);
        redaction_pointer(&frame, map, Pointer::Down, 88., 65.);
        redaction_pointer(&frame, map, Pointer::Drag, 110., 85.);
        let dragging = preview(&frame, bounds);
        redaction_pointer(&frame, map, Pointer::Up, 110., 85.);
        let finished = preview(&frame, bounds);
        let both = copy_bytes(&frame);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blackout.png");
        frame
            .export(|shot| {
                export::save_selected(Some(&path), shot)?;
                Ok(Outcome::Done)
            })
            .unwrap();
        assert_eq!(std::fs::read(path).unwrap(), both);
        let copied = decode(&both);
        assert_eq!((copied.pixelsWide(), copied.pixelsHigh()), (101, 77));
        for y in 0..77 {
            for x in 0..101 {
                let covered =
                    ((2..30).contains(&x) && (5..22).contains(&y)) || (x >= 88 && y >= 65);
                let expected = if covered {
                    [0, 0, 0, 255]
                } else {
                    rgba(&original, x, y)
                };
                assert_eq!(rgba(&copied, x, y), expected, "PNG ({x}, {y})");
                assert_eq!(
                    rgba(&dragging, 539 + x, 403 + y),
                    expected,
                    "draft ({x}, {y})"
                );
                assert_eq!(
                    rgba(&finished, 539 + x, 403 + y),
                    expected,
                    "preview ({x}, {y})"
                );
            }
        }
        edit(&frame, map, Action::Undo);
        assert_eq!(copy_bytes(&frame), first);
        edit(&frame, map, Action::Undo);
        assert_eq!(copy_bytes(&frame), clean);
        edit(&frame, map, Action::Redo);
        edit(&frame, map, Action::Redo);
        assert_eq!(copy_bytes(&frame), both);
    });
}

#[test]
fn redaction_respects_arrow_order_and_shares_history_with_text() {
    autoreleasepool(|_| {
        let (frame, bounds, map) = redaction_canvas(false, 1., 1.);
        let clean = copy_bytes(&frame);
        let arrow = || {
            edit(&frame, map, Action::Tool(Tool::Arrow));
            redaction_pointer(&frame, map, Pointer::Down, 8., 36.);
            redaction_pointer(&frame, map, Pointer::Up, 90., 36.);
        };
        let mosaic = || {
            edit(&frame, map, Action::Tool(Tool::Mosaic));
            redaction_pointer(&frame, map, Pointer::Down, 3., 5.);
            redaction_pointer(&frame, map, Pointer::Up, 101., 77.);
        };
        arrow();
        let arrow_only = copy_bytes(&frame);
        let arrow_png = decode(&arrow_only);
        assert_eq!(rgba(&arrow_png, 30, 36), [255, 0, 0, 255]);
        mosaic();
        let arrow_then_mosaic = copy_bytes(&frame);
        let mosaic_png = decode(&arrow_then_mosaic);
        let averaged = reference_mosaic(
            |x, y| rgba(&arrow_png, x as isize, y as isize),
            MOSAIC_AREA,
            16,
            30,
            36,
        );
        assert_eq!(rgba(&mosaic_png, 30, 36), averaged);
        assert_ne!(averaged, [255, 0, 0, 255]);
        edit(&frame, map, Action::Undo);
        assert_eq!(copy_bytes(&frame), arrow_only);
        edit(&frame, map, Action::Redo);
        assert_eq!(copy_bytes(&frame), arrow_then_mosaic);
        for _ in 0..2 {
            edit(&frame, map, Action::Undo);
        }
        assert_eq!(copy_bytes(&frame), clean);

        mosaic();
        let mosaic_only = copy_bytes(&frame);
        arrow();
        let mosaic_then_arrow = copy_bytes(&frame);
        assert_eq!(rgba(&decode(&mosaic_then_arrow), 30, 36), [255, 0, 0, 255]);

        edit(&frame, map, Action::Tool(Tool::Blackout));
        redaction_pointer(&frame, map, Pointer::Down, 3., 5.);
        redaction_pointer(&frame, map, Pointer::Up, 101., 28.);
        let with_blackout = copy_bytes(&frame);
        edit(&frame, map, Action::Tool(Tool::Text));
        edit(&frame, map, Action::FontSize(FontSize::Small));
        edit(&frame, map, Action::Color(Color::White));
        redaction_pointer(&frame, map, Pointer::Down, 6., 6.);
        frame.editor.borrow_mut().end_text(Some("PIN".into()));
        let with_text = copy_bytes(&frame);
        let copied = decode(&with_text);
        let finished = preview(&frame, bounds);
        assert!((6..60).any(|x| (6..28).any(|y| rgb(&copied, x, y) == [255; 3])));
        for y in 0..77 {
            for x in 0..101 {
                assert_eq!(rgba(&finished, 539 + x, 403 + y), rgba(&copied, x, y));
            }
        }

        let history = [
            clean,
            mosaic_only,
            mosaic_then_arrow,
            with_blackout,
            with_text,
        ];
        for expected in history[..4].iter().rev() {
            edit(&frame, map, Action::Undo);
            assert_eq!(&copy_bytes(&frame), expected);
        }
        for expected in &history[1..] {
            edit(&frame, map, Action::Redo);
            assert_eq!(&copy_bytes(&frame), expected);
        }
    });
}

#[test]
fn pin_owns_flattened_png_after_retina_session_ends() {
    autoreleasepool(|_| {
        let (frame, bounds, map) = redaction_canvas(false, 2., 2.);
        for (tool, start, end) in [
            (Tool::Mosaic, (3., 5.), (50., 32.)),
            (Tool::Arrow, (8., 40.), (90., 40.)),
        ] {
            edit(&frame, map, Action::Tool(tool));
            redaction_pointer(&frame, map, Pointer::Down, start.0, start.1);
            redaction_pointer(&frame, map, Pointer::Up, end.0, end.1);
        }
        edit(&frame, map, Action::Tool(Tool::Text));
        redaction_pointer(&frame, map, Pointer::Down, 6., 48.);
        frame.editor.borrow_mut().end_text(Some("PIN".into()));
        assert_eq!(frame.editor.borrow().annotations().len(), 3);
        let expected = copy_bytes(&frame);
        let mut pinned = None;
        let result = frame.perform(
            Action::Pin,
            |_| panic!(),
            |_| panic!(),
            |shot, pixels| {
                let rect = view_rect(bounds, map.logical_rect(pixels));
                assert_eq!(rect.size, NSSize::new(50.5, 38.5));
                assert_eq!(rect.origin, NSPoint::new(269.5, 0.));
                pinned = Some(shot);
                Ok(())
            },
        );
        assert_eq!(result, Ok(Outcome::Done));
        drop(frame);
        let shot = pinned.unwrap();
        assert_eq!((shot.width, shot.height), (101, 77));
        assert_eq!(shot.png, expected);
    });
}

fn window_fixture() -> (Frozen, PixelMapping) {
    let mut frame = fixture();
    let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(320., 240.));
    frame.windows = WindowSnapshot::from_bounds(
        bounds,
        mapping(bounds, &frame.image).overlay,
        [
            NSRect::new(NSPoint::new(20., 15.), NSSize::new(200., 150.)),
            NSRect::new(NSPoint::new(125., 70.), NSSize::new(160., 120.)),
        ],
    );
    let map = mapping(bounds, &frame.image);
    (frame, map)
}

#[test]
fn window_preview_commits_a_frozen_crop_and_all_eight_handles_resize_it() {
    autoreleasepool(|_| {
        let (frame, map) = window_fixture();
        let center = Point::new(160., 100.);
        let rect = map.logical_rect(CROP);
        assert!(frame.update_hover(Some(center), map.overlay));
        assert_eq!(frame.candidate.get(), Some(rect));
        assert!(frame.toolbar(map).is_none());
        assert!(frame.prepare_export().unwrap().is_none());
        assert!(frame.update_hover(None, map.overlay));

        let select = || {
            frame.pointer(Pointer::Down, center, map);
            assert_eq!(frame.selection.get(), Selection::Empty);
            frame.pointer(Pointer::Up, Point::new(162., 102.), map);
            assert_eq!(frame.selection.get(), Selection::Selected(CROP));
        };
        select();
        assert_eq!(frame.candidate.get(), None);
        assert!(!frame.update_hover(Some(Point::new(260., 100.)), map.overlay));
        assert!(frame.toolbar(map).is_some());
        let (shot, pixels) = frame.prepare_export().unwrap().unwrap();
        assert_eq!(pixels, CROP);
        assert_eq!(shot.png, export::crop(&frame.image, CROP, &[]).unwrap().png);

        for (_, anchor) in Handle::positions(rect) {
            frame.selection.set(Selection::Empty);
            select();
            let (dx, x) = if anchor.x == rect.left {
                (2., 4)
            } else if anchor.x == rect.right {
                (-2., 0)
            } else {
                (0., 0)
            };
            let (dy, y) = if anchor.y == rect.top {
                (3., 6)
            } else if anchor.y == rect.bottom {
                (-3., 0)
            } else {
                (0., 0)
            };
            frame.pointer(Pointer::Down, anchor, map);
            frame.pointer(Pointer::Up, Point::new(anchor.x + dx, anchor.y + dy), map);
            assert_eq!(
                frame.selection.get(),
                Selection::Selected(PixelRect {
                    x: CROP.x + x,
                    y: CROP.y + y,
                    width: CROP.width - (dx.abs() * 2.) as usize,
                    height: CROP.height - (dy.abs() * 2.) as usize,
                }),
                "handle at {anchor:?}"
            );
        }
    });
}

#[test]
fn window_drag_uses_the_original_anchor_even_after_returning_below_threshold() {
    autoreleasepool(|_| {
        let (frame, map) = window_fixture();
        let start = Point::new(30., 30.);
        let near = Point::new(32., 31.);
        frame.pointer(Pointer::Down, start, map);
        frame.pointer(Pointer::Drag, near, map);
        assert_eq!(frame.selection.get(), Selection::Empty);
        frame.pointer(Pointer::Drag, Point::new(45., 50.), map);
        assert_eq!(frame.candidate.get(), None);
        frame.pointer(Pointer::Up, near, map);
        assert_eq!(
            frame.selection.get(),
            Selection::Selected(PixelRect {
                x: 60,
                y: 60,
                width: 4,
                height: 2
            })
        );
    });
}

#[test]
fn hover_switches_from_fullscreen_to_both_windows_and_back_before_click() {
    autoreleasepool(|_| {
        let (frame, map) = window_fixture();
        let desktop = Point::new(5., 5.);
        let window_a = Point::new(30., 30.);
        let window_b = Point::new(260., 100.);
        let full = PixelRect {
            x: 0,
            y: 0,
            width: map.image.0,
            height: map.image.1,
        };
        let fullscreen = map.logical_rect(full);
        let second_window = Rect::between(Point::new(125., 70.), Point::new(285., 190.));

        for (point, candidate) in [
            (desktop, fullscreen),
            (window_a, map.logical_rect(CROP)),
            (window_b, second_window),
            (desktop, fullscreen),
        ] {
            assert!(frame.update_hover(Some(point), map.overlay));
            assert_eq!(frame.candidate.get(), Some(candidate));
            assert_eq!(frame.selection.get(), Selection::Empty);
        }

        frame.pointer(Pointer::Down, desktop, map);
        assert_eq!(frame.selection.get(), Selection::Empty);
        frame.pointer(Pointer::Up, desktop, map);
        assert_eq!(frame.selection.get(), Selection::Selected(full));
        assert_eq!(frame.candidate.get(), None);
        assert!(!frame.update_hover(Some(window_a), map.overlay));
        assert_eq!(frame.selection.get(), Selection::Selected(full));
    });
}

#[test]
fn fullscreen_candidate_on_window_miss_is_confirmed_only_on_click() {
    autoreleasepool(|_| {
        let (frame, map) = window_fixture();
        let overlap = Point::new(160., 100.);
        let blank = Point::new(5., 5.);
        let full = PixelRect {
            x: 0,
            y: 0,
            width: map.image.0,
            height: map.image.1,
        };

        assert!(frame.update_hover(Some(overlap), map.overlay));
        assert_eq!(frame.candidate.get(), Some(map.logical_rect(CROP)));
        assert!(frame.update_hover(Some(blank), map.overlay));
        assert_eq!(frame.candidate.get(), Some(map.logical_rect(full)));
        assert!(!frame.update_hover(Some(Point::new(6., 6.)), map.overlay));
        assert!(frame.toolbar(map).is_none());
        assert!(frame.prepare_export().unwrap().is_none());

        frame.pointer(Pointer::Down, blank, map);
        assert_eq!(frame.selection.get(), Selection::Empty);
        frame.pointer(Pointer::Up, blank, map);
        assert_eq!(frame.selection.get(), Selection::Selected(full));
        assert_eq!(frame.candidate.get(), None);
        assert!(!frame.update_hover(Some(overlap), map.overlay));
        assert!(frame.toolbar(map).is_some());

        let (shot, pixels) = frame.prepare_export().unwrap().unwrap();
        assert_eq!(pixels, full);
        assert_eq!((shot.width, shot.height), map.image);
        assert_eq!(shot.png, export::encode(&frame.image).unwrap().png);
    });
}

#[test]
fn fullscreen_candidate_drag_from_blank_space_starts_at_the_press_position() {
    autoreleasepool(|_| {
        for send_drag in [true, false] {
            let (frame, map) = window_fixture();
            let blank = Point::new(5., 5.);
            let endpoint = Point::new(80., 90.);
            let expected = PixelRect {
                x: 10,
                y: 10,
                width: 150,
                height: 170,
            };

            frame.pointer(Pointer::Down, blank, map);
            frame.pointer(Pointer::Drag, Point::new(7., 6.), map);
            assert_eq!(frame.selection.get(), Selection::Empty);
            assert!(frame.candidate.get().is_some());
            if send_drag {
                frame.pointer(Pointer::Drag, endpoint, map);
                assert_eq!(frame.candidate.get(), None);
                assert_eq!(frame.selection.get().pixels(), Some(expected));
            }
            frame.pointer(Pointer::Up, endpoint, map);
            assert_eq!(frame.selection.get(), Selection::Selected(expected));
            assert_eq!(frame.candidate.get(), None);
        }
    });
}

#[test]
fn fullscreen_candidate_uses_only_the_session_display_with_mixed_scale_neighbors() {
    autoreleasepool(|_| {
        let left = NSRect::new(NSPoint::new(-320., -60.), NSSize::new(320., 240.));
        let right = NSRect::new(NSPoint::ZERO, NSSize::new(480., 300.));
        let crossing = NSRect::new(NSPoint::new(-20., 30.), NSSize::new(60., 70.));
        let mut left_frame = fixture();
        let right_image = renderer::crop_image(
            &left_frame.image,
            PixelRect {
                x: 0,
                y: 0,
                width: 480,
                height: 300,
            },
        )
        .unwrap();
        let mut right_frame = Frozen::new(right_image, WindowSnapshot::default());

        for (frame, screen, window, neighbor, expected) in [
            (
                &mut left_frame,
                left,
                Point::new(310., 100.),
                Point::new(320., 100.),
                (640, 480),
            ),
            (
                &mut right_frame,
                right,
                Point::new(10., 40.),
                Point::new(-1., 40.),
                (480, 300),
            ),
        ] {
            let map = mapping(screen, &frame.image);
            frame.windows = WindowSnapshot::from_bounds(screen, map.overlay, [crossing]);
            let blank = Point::new(100., 100.);
            let full = PixelRect {
                x: 0,
                y: 0,
                width: expected.0,
                height: expected.1,
            };
            let full_rect = map.logical_rect(full);

            assert!(frame.update_hover(Some(window), map.overlay));
            let clipped_window = frame.windows.hit(window).unwrap();
            assert_eq!(frame.candidate.get(), Some(clipped_window));
            assert_ne!(clipped_window, full_rect);
            assert!(frame.update_hover(Some(blank), map.overlay));
            assert_eq!(frame.candidate.get(), Some(full_rect));
            assert!(frame.update_hover(Some(neighbor), map.overlay));
            assert_eq!(frame.candidate.get(), None);

            frame.pointer(Pointer::Down, blank, map);
            frame.pointer(Pointer::Up, blank, map);
            assert_eq!(frame.selection.get(), Selection::Selected(full));
        }
    });
}

#[test]
fn double_click_copies_selection_without_adding_a_brush_dot() {
    autoreleasepool(|_| {
        let frame = fixture();
        let map = mapping(
            NSRect::new(NSPoint::ZERO, NSSize::new(640., 480.)),
            &frame.image,
        );
        frame.selection.set(Selection::Selected(CROP));
        let at = Point::new(180., 140.);
        for brush in [false, true] {
            if brush {
                frame.editor.borrow_mut().select_tool(Tool::Freehand);
                let dot = Point::new(100., 100.);
                frame.mouse_down(1, dot, map);
                frame.pointer(Pointer::Up, dot, map);
            }
            let expected = copy_bytes(&frame);
            assert_eq!(frame.mouse_down(1, at, map), None);
            assert_eq!(frame.pointer(Pointer::Up, at, map), None);
            let action = frame.mouse_down(2, at, map).unwrap();
            assert_eq!(action, Action::Copy);
            assert_eq!(
                frame.perform(
                    action,
                    |_| Err("写入失败".into()),
                    |_| unreachable!(),
                    |_, _| unreachable!()
                ),
                Err("写入失败".into())
            );
            assert_eq!(frame.selection.get(), Selection::Selected(CROP));
            assert_eq!(
                frame.perform(
                    action,
                    |shot| {
                        assert_eq!(shot.png, expected);
                        Ok(())
                    },
                    |_| unreachable!(),
                    |_, _| unreachable!()
                ),
                Ok(Outcome::Done)
            );
        }
    });
}

#[test]
fn double_click_outside_selection_or_on_toolbar_does_not_copy() {
    autoreleasepool(|_| {
        let frame = fixture();
        let map = mapping(
            NSRect::new(NSPoint::ZERO, NSSize::new(640., 480.)),
            &frame.image,
        );
        frame.selection.set(Selection::Selected(CROP));
        assert_eq!(frame.mouse_down(2, Point::new(5., 5.), map), None);
        frame.selection.set(Selection::Selected(PixelRect {
            x: 0,
            y: 0,
            width: 640,
            height: 480,
        }));
        let button = &frame.toolbar(map).unwrap().buttons()[0];
        let r = button.rect;
        let at = Point::new((r.left + r.right) / 2., (r.top + r.bottom) / 2.);
        assert_eq!(frame.mouse_down(2, at, map), None);
        assert_eq!(frame.pointer(Pointer::Up, at, map), Some(button.action));
    });
}
