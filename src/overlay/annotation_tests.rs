//! 只使用人工测试图、离屏上下文、内存 NSPasteboardItem 和独立临时目录。
use super::{tests::rgb, *};
use crate::editor::{
    Tool,
    annotation::{Annotation, Color, FontSize, LineWidth, StrokeStyle},
};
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
        frame.perform(clicked, |_| panic!("不应复制"), |_| panic!("不应保存")),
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
            bar.draw(&cg, |r| view_rect(bounds, r), &frame.editor.borrow(), None);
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
            Action::Undo,
            Action::Redo,
            Action::Cancel,
        ] {
            assert_eq!(
                frame.perform(action, |_| panic!(), |_| panic!()),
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
            frame.perform(Action::Cancel, |_| panic!(), |_| panic!()),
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
            frame.pointer(
                Pointer::Down,
                Point::new((40. + x) / 2., (30. + y) / 2.),
                map,
            );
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
        for action in [Action::Copy, Action::Save] {
            assert_eq!(
                frame.perform(action, |_| panic!(), |_| panic!()),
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
