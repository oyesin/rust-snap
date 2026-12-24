mod input;
use std::cell::{Cell, RefCell};

use crate::{
    capture::Frame,
    clipboard,
    display::{Display, logical_point, mapping, view_rect},
    editor::{Editor, annotation::Annotation},
    export,
    geometry::{PixelMapping, PixelRect, Point, Rect, Size},
    renderer,
    selection::{Handle, Selection},
    toolbar::{Action, Toolbar},
    window_detection::WindowSnapshot,
};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::Retained, runtime::AnyObject,
};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSEventModifierFlags as Modifiers, NSEventType, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSGraphicsContext, NSPanel, NSSavePanel,
    NSScreen, NSScreenSaverWindowLevel, NSStringDrawing, NSTrackingArea, NSTrackingAreaOptions,
    NSView, NSWindowAnimationBehavior, NSWindowCollectionBehavior as Behavior, NSWindowStyleMask,
};
use objc2_core_graphics::{CGContext, CGInterpolationQuality};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

struct Frozen {
    image: Frame,
    windows: WindowSnapshot,
    candidate: Cell<Option<Rect>>,
    candidate_press: Cell<Option<Point>>,
    selection: Cell<Selection>,
    editor: RefCell<Editor>,
    preview_base: RefCell<Option<PreviewBase>>,
    input: RefCell<Option<input::Input>>,
    pressed: Cell<Option<Action>>,
    click_revision: Cell<Option<usize>>,
    cursor: Cell<Option<Point>>,
    export_error: RefCell<Option<String>>,
    save_panel: RefCell<Option<Retained<NSSavePanel>>>,
}

const SELECTION_DRAG_THRESHOLD: f64 = 4.;

struct PreviewBase {
    selection: PixelRect,
    revision: usize,
    image: Frame,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pointer {
    Down,
    Drag,
    Up,
}

fn shortcut(code: u16, flags: Modifiers) -> Option<Action> {
    let modifiers =
        flags & (Modifiers::Command | Modifiers::Control | Modifiers::Option | Modifiers::Shift);
    match code {
        0x35 => Some(Action::Cancel),
        0x24 | 0x4c if modifiers.is_empty() => Some(Action::Copy),
        0x01 if modifiers == Modifiers::Command => Some(Action::Save), // kVK_ANSI_S
        0x06 if modifiers == Modifiers::Command => Some(Action::Undo), // kVK_ANSI_Z
        0x06 if modifiers == (Modifiers::Command | Modifiers::Shift) => Some(Action::Redo),
        _ => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    KeepOpen,
    Done,
}

impl Frozen {
    fn new(image: Frame, windows: WindowSnapshot) -> Self {
        Self {
            image,
            windows,
            candidate: Cell::default(),
            candidate_press: Cell::default(),
            selection: Cell::default(),
            editor: RefCell::default(),
            preview_base: RefCell::default(),
            input: RefCell::default(),
            pressed: Cell::default(),
            click_revision: Cell::default(),
            cursor: Cell::default(),
            export_error: RefCell::default(),
            save_panel: RefCell::default(),
        }
    }

    fn update_hover(&self, point: Option<Point>, overlay: Size) -> bool {
        if self.selection.get() != Selection::Empty || self.candidate_press.get().is_some() {
            return false;
        }
        // 右、下边界属于遮罩外。目标显示器的范围来自当前会话的视图尺寸。
        let candidate = point
            .filter(|p| (0. ..overlay.width).contains(&p.x) && (0. ..overlay.height).contains(&p.y))
            .map(|p| {
                self.windows.hit(p).unwrap_or(Rect {
                    left: 0.,
                    top: 0.,
                    right: overlay.width,
                    bottom: overlay.height,
                })
            });
        self.candidate.replace(candidate) != candidate
    }

    fn select_region(&self, event: Pointer, point: Point, map: PixelMapping) {
        let mut selection = self.selection.get();
        if event == Pointer::Down {
            self.update_hover(Some(point), map.overlay);
            if self.candidate.get().is_some() {
                self.candidate_press.set(Some(point));
                return;
            }
        }
        if let Some(anchor) = self.candidate_press.get() {
            let distance = (point.x - anchor.x).hypot(point.y - anchor.y);
            if distance <= SELECTION_DRAG_THRESHOLD {
                if event == Pointer::Up {
                    self.candidate_press.set(None);
                    if let Some(pixels) = self
                        .candidate
                        .take()
                        .and_then(|rect| rect.pixels(map.overlay, map.image))
                    {
                        self.selection.set(Selection::Selected(pixels));
                    }
                }
                return;
            }
            // 超过阈值后从最初按下处开始框选，回拖也不会确认候选选区。
            self.candidate_press.set(None);
            self.candidate.set(None);
            selection.down(anchor, map);
        }
        match event {
            Pointer::Down => selection.down(point, map),
            Pointer::Drag => selection.drag(point, map),
            Pointer::Up => selection.up(point, map),
        }
        self.selection.set(selection);
        if event == Pointer::Up {
            self.update_hover(Some(point), map.overlay);
        }
    }

    fn toolbar(&self, map: PixelMapping) -> Option<Toolbar> {
        match self.selection.get() {
            Selection::Selected(r) => Some(Toolbar::new(
                map.logical_rect(r),
                map.overlay,
                &self.editor.borrow(),
            )),
            _ => None,
        }
    }

    fn mouse_down(&self, clicks: isize, point: Point, map: PixelMapping) -> Option<Action> {
        let first = self.click_revision.take();
        if let Selection::Selected(rect) = self.selection.get()
            && map.logical_rect(rect).contains(point)
            && !self
                .toolbar(map)
                .is_some_and(|bar| bar.rect.contains(point))
            && self.editor.borrow().text_position().is_none()
        {
            let mut editor = self.editor.borrow_mut();
            if clicks == 2 {
                // 画笔单击会提交圆点。只撤销本次双击第一下生成的点，保留拖画的笔迹。
                if first.is_some_and(|revision| editor.revision() == revision + 1)
                    && matches!(editor.annotations().last(), Some(Annotation::Freehand { points, .. }) if points.len() == 1)
                {
                    editor.undo();
                }
                return Some(Action::Copy);
            }
            self.click_revision.set(Some(editor.revision()));
        }
        self.pointer(Pointer::Down, point, map)
    }

    fn pointer(&self, event: Pointer, point: Point, map: PixelMapping) -> Option<Action> {
        if event == Pointer::Drag {
            self.click_revision.set(None);
        }
        self.cursor.set(Some(point));
        let hit = || self.toolbar(map).and_then(|bar| bar.hit(point));
        if event == Pointer::Down {
            self.pressed.set(hit());
        }
        // 工具栏可能覆盖选区。按下后独占整次手势，松开时仍在原按钮才触发。
        if let Some(action) = self.pressed.get() {
            if event == Pointer::Up {
                self.pressed.set(None);
                return (hit() == Some(action)).then_some(action);
            }
            return None;
        }

        let mut editor = self.editor.borrow_mut();
        if editor.locked() {
            let r = self.selection.get().pixels()?;
            let local = map.local_pixel(point, r);
            match event {
                Pointer::Down if map.logical_rect(r).contains(point) => editor.begin(local),
                Pointer::Down => (),
                Pointer::Drag => editor.drag(local),
                Pointer::Up => {
                    editor.drag(local);
                    editor.finish();
                }
            }
        } else {
            self.select_region(event, point, map);
        }
        None
    }

    fn draw_content(&self, cg: &CGContext, bounds: NSRect) -> Result<(), String> {
        CGContext::set_interpolation_quality(Some(cg), CGInterpolationQuality::None);
        CGContext::draw_image(Some(cg), bounds, Some(&self.image));
        if let Selection::Selected(pixels) = self.selection.get() {
            let map = mapping(bounds, &self.image);
            let target = view_rect(bounds, map.logical_rect(pixels));
            let editor = self.editor.borrow();
            if editor
                .preview()
                .any(|a| matches!(a, Annotation::Redaction { .. }))
            {
                if let Err(error) = self.draw_redacted(cg, bounds, map, pixels, &editor) {
                    // 合成失败时把选区遮住，错误在尺寸标签旁显示。
                    CGContext::set_rgb_fill_color(Some(cg), 0., 0., 0., 1.);
                    CGContext::fill_rect(Some(cg), target);
                    return Err(error);
                }
            } else {
                self.preview_base.take();
                renderer::draw(cg, target, (pixels.width, pixels.height), editor.preview());
            }
        }
        Ok(())
    }

    fn draw_redacted(
        &self,
        cg: &CGContext,
        bounds: NSRect,
        map: PixelMapping,
        pixels: PixelRect,
        editor: &Editor,
    ) -> Result<(), String> {
        let target = |area| view_rect(bounds, map.logical_rect(area));
        let mut cache = self.preview_base.borrow_mut();
        let revision = editor.revision();
        if !cache
            .as_ref()
            .is_some_and(|base| base.selection == pixels && base.revision == revision)
        {
            let cropped = renderer::crop_image(&self.image, pixels)?;
            let image = renderer::composite(cropped, editor.annotations())?;
            *cache = Some(PreviewBase {
                selection: pixels,
                revision,
                image,
            });
        }
        let base = &cache.as_ref().unwrap().image;
        match editor.draft() {
            Some(&Annotation::Redaction {
                bounds: area,
                effect,
            }) => {
                // 每次拖动只在草稿矩形内取样，已提交的像素保持缓存。
                let crop = renderer::crop_image(base, area)?;
                let patch = renderer::composite(
                    crop,
                    &[Annotation::Redaction {
                        bounds: PixelRect { x: 0, y: 0, ..area },
                        effect,
                    }],
                )?;
                renderer::replace_image(cg, target(pixels), base);
                renderer::replace_image(
                    cg,
                    target(PixelRect {
                        x: pixels.x + area.x,
                        y: pixels.y + area.y,
                        ..area
                    }),
                    &patch,
                );
            }
            Some(draft) => {
                let preview = renderer::composite(base.clone(), std::slice::from_ref(draft))?;
                renderer::replace_image(cg, target(pixels), &preview);
            }
            None => renderer::replace_image(cg, target(pixels), base),
        }
        Ok(())
    }

    fn redaction_draft(&self) -> Option<PixelRect> {
        let pixels = self.selection.get().pixels()?;
        let editor = self.editor.borrow();
        let Some(&Annotation::Redaction { bounds, .. }) = editor.draft() else {
            return None;
        };
        Some(PixelRect {
            x: pixels.x + bounds.x,
            y: pixels.y + bounds.y,
            ..bounds
        })
    }

    fn perform(
        &self,
        action: Action,
        copy: impl FnOnce(&export::Screenshot) -> Result<(), String>,
        save: impl FnOnce(&export::Screenshot) -> Result<Outcome, String>,
        pin: impl FnOnce(export::Screenshot, PixelRect) -> Result<(), String>,
    ) -> Result<Outcome, String> {
        if self.editor.borrow().text_position().is_some()
            && !matches!(
                action,
                Action::Color(_) | Action::FontSize(_) | Action::CancelText | Action::ConfirmText
            )
        {
            return Ok(Outcome::KeepOpen);
        }
        match action {
            Action::Tool(tool) => self.editor.borrow_mut().select_tool(tool),
            Action::Color(color) => self.editor.borrow_mut().style.color = color,
            Action::FontSize(size) => self.editor.borrow_mut().font_size = size,
            Action::MosaicSize(size) => self.editor.borrow_mut().mosaic_size = size,
            Action::ConfirmText | Action::CancelText => {
                self.end_text(action == Action::ConfirmText)
            }
            Action::Width(width) => self.editor.borrow_mut().style.width = width,
            Action::Undo => self.editor.borrow_mut().undo(),
            Action::Redo => self.editor.borrow_mut().redo(),
            Action::Cancel => return Ok(Outcome::Done),
            Action::Copy => return self.export(|shot| copy(shot).map(|()| Outcome::Done)),
            Action::Save => return self.export(save),
            Action::Pin => {
                if let Some((shot, pixels)) = self.prepare_export()? {
                    pin(shot, pixels)?;
                    return Ok(Outcome::Done);
                }
            }
        }
        if matches!(action, Action::Color(_) | Action::FontSize(_)) {
            self.style_input();
        }
        Ok(Outcome::KeepOpen)
    }

    fn export(
        &self,
        write: impl FnOnce(&export::Screenshot) -> Result<Outcome, String>,
    ) -> Result<Outcome, String> {
        match self.prepare_export()? {
            Some((shot, _)) => write(&shot),
            None => Ok(Outcome::KeepOpen),
        }
    }

    fn prepare_export(&self) -> Result<Option<(export::Screenshot, PixelRect)>, String> {
        let Some(pixels) = self.selection.get().pixels() else {
            return Ok(None);
        };
        // 画笔和遮盖必须等到松手，文字必须先退出编辑。
        if !self.editor.borrow().can_export() {
            return Ok(None);
        }
        // 按键也可能发生在拖动中。模态对话框会接管 mouseUp，固定当前预览以便取消后继续编辑。
        self.selection.set(Selection::Selected(pixels));
        self.pressed.set(None);
        self.editor.borrow_mut().finish();
        let shot = export::crop(&self.image, pixels, self.editor.borrow().annotations())?;
        Ok(Some((shot, pixels)))
    }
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
        fn mouse_down(&self, event: &NSEvent) { self.pointer(event, Pointer::Down); }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) { self.pointer(event, Pointer::Drag); }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) { self.pointer(event, Pointer::Up); }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) { self.hover_at(Some(event.locationInWindow())); }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) { self.hover_at(Some(event.locationInWindow())); }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _: &NSEvent) { self.hover_at(None); }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) {
            let Some(context) = NSGraphicsContext::currentContext() else { return };
            let cg = context.CGContext();
            let bounds = self.bounds();
            let frozen = self.ivars();
            let preview_error = frozen.draw_content(&cg, bounds).err();
            let map = mapping(bounds, &frozen.image);
            let pixels = frozen.selection.get().pixels();
            let preview = pixels.map(|r| map.logical_rect(r));
            let hover = frozen.candidate.get();
            draw_mask(&cg, bounds, preview.or(hover));
            if let (Some(rect), Some(pixels)) = (preview, pixels) {
                let bar = frozen.toolbar(map);
                let editor = frozen.editor.borrow();
                draw_selection(&cg, bounds, rect, editor.locked());
                let error = frozen.export_error.borrow().clone();
                draw_label(&cg, bounds, rect, pixels, error.as_deref().or(preview_error.as_deref()), bar);
                frozen.draw_input_frame(&cg);
                if let Some(bar) = bar {
                    let hovered = frozen.cursor.get().and_then(|p| bar.hit(p));
                    bar.draw(&cg, |r| view_rect(bounds, r), &editor, frozen.pressed.get(), hovered);
                }
            } else if let Some(rect) = hover {
                draw_border(&cg, bounds, rect);
            }
        }
    }
);

impl FrozenView {
    fn hover_at(&self, point: Option<NSPoint>) {
        let bounds = self.bounds();
        let point = point.map(|p| logical_point(bounds, self.convertPoint_fromView(p, None)));
        let overlay = Size {
            width: bounds.size.width,
            height: bounds.size.height,
        };
        let frozen = self.ivars();
        let previous = frozen.cursor.replace(point);
        if let Some(bar) = frozen.toolbar(mapping(bounds, &frozen.image)) {
            let hit = |p| bar.hit(p);
            if previous.and_then(hit) != point.and_then(hit) {
                self.setNeedsDisplay(true);
            }
        } else if frozen.update_hover(point, overlay) {
            self.setNeedsDisplay(true);
        }
    }

    fn pointer(&self, event: &NSEvent, kind: Pointer) {
        let bounds = self.bounds();
        let point = self.convertPoint_fromView(event.locationInWindow(), None);
        let frozen = self.ivars();
        let had_error = frozen.export_error.take().is_some();
        let map = mapping(bounds, &frozen.image);
        let previous = frozen.redaction_draft();
        let point = logical_point(bounds, point);
        let action = match kind {
            Pointer::Down => frozen.mouse_down(event.clickCount(), point, map),
            Pointer::Drag | Pointer::Up => frozen.pointer(kind, point, map),
        };
        if let Some(action) = action {
            // 保存框可能重入 AppKit，关闭会话也会卸载视图，处理完成前保留接收者。
            self.retain().handle(action);
        } else {
            let position = frozen.editor.borrow().text_position();
            if kind == Pointer::Down
                && frozen.input.borrow().is_none()
                && let Some(position) = position
            {
                self.open_input(position);
            }
            let current = frozen.redaction_draft();
            if kind == Pointer::Drag && !had_error && (previous.is_some() || current.is_some()) {
                if previous != current {
                    for area in previous.into_iter().chain(current) {
                        self.setNeedsDisplayInRect(view_rect(bounds, map.logical_rect(area)));
                    }
                }
            } else {
                self.setNeedsDisplay(true);
            }
        }
    }

    fn save(&self, shot: &export::Screenshot) -> Result<Outcome, String> {
        let window = self.window().ok_or("截图窗口已关闭")?;
        // 屏保层级的非激活面板会挡住保存框。只隐藏窗口，会话继续持有原图和选区。
        window.orderOut(None);
        let mtm = self.mtm();
        let panel = NSSavePanel::savePanel(mtm);
        self.ivars().save_panel.replace(Some(panel.clone()));
        let result = export::save_from_panel(mtm, &panel, shot, || {
            let Some(window) = self.session_window() else {
                return false;
            };
            if let Err(error) = window.ivars().current_screen(mtm) {
                eprintln!("RustSnap：已取消截图，{error}");
                crate::app::end_session(mtm);
                return false;
            }
            true
        });
        self.ivars().save_panel.take();
        match result? {
            export::SaveResult::Cancelled => Ok(Outcome::KeepOpen),
            export::SaveResult::Saved => Ok(Outcome::Done),
        }
    }

    fn session_window(&self) -> Option<Retained<Panel>> {
        self.window()?.downcast().ok()
    }

    fn handle(&self, action: Action) {
        let mtm = self.mtm();
        let Some(window) = self.session_window() else {
            return;
        };
        let screen = match window.ivars().current_screen(mtm) {
            Ok(screen) => screen,
            Err(error) => {
                eprintln!("RustSnap：已取消截图，{error}");
                return crate::app::end_session(mtm);
            }
        };
        self.ivars().export_error.take();
        let result = self.ivars().perform(
            action,
            |shot| clipboard::copy(mtm, shot),
            |shot| self.save(shot),
            |shot, pixels| {
                let bounds = self.bounds();
                let rect = mapping(bounds, &self.ivars().image).logical_rect(pixels);
                let local = self.convertRect_toView(view_rect(bounds, rect), None);
                crate::pin::show(
                    mtm,
                    shot,
                    window.convertRectToScreen(local),
                    screen.visibleFrame(),
                )
            },
        );
        // 保存框的嵌套事件循环可能已经取消了本次会话。
        if self.session_window().is_none() {
            return;
        }
        match result {
            Ok(Outcome::Done) => return crate::app::end_session(mtm),
            Ok(Outcome::KeepOpen) => (),
            Err(error) => {
                let operation = match action {
                    Action::Copy => "复制",
                    Action::Pin => "钉图",
                    _ => "保存",
                };
                let message = format!("{operation}失败：{error}");
                eprintln!("RustSnap：{message}");
                self.ivars().export_error.replace(Some(message));
            }
        }
        // runModal 允许 AppKit 重入，已从窗口卸载的视图不应重新显示。
        if action == Action::Save
            && let Some(window) = self.window()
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

fn draw_border(cg: &CGContext, bounds: NSRect, rect: Rect) {
    let border = view_rect(bounds, rect);
    CGContext::set_rgb_stroke_color(Some(cg), 0., 0., 0., 0.65);
    CGContext::stroke_rect_with_width(Some(cg), border, 3.);
    CGContext::set_rgb_stroke_color(Some(cg), 0.1, 0.8, 1., 1.);
    CGContext::stroke_rect_with_width(Some(cg), border, 1.5);
}

fn draw_selection(cg: &CGContext, bounds: NSRect, rect: Rect, locked: bool) {
    draw_border(cg, bounds, rect);
    if locked {
        return;
    }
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

fn draw_label(
    cg: &CGContext,
    bounds: NSRect,
    r: Rect,
    pixels: PixelRect,
    error: Option<&str>,
    bar: Option<Toolbar>,
) {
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
    let mut above = r.top;
    let mut below = r.bottom;
    if let Some(bar) = bar {
        if bar.rect.bottom <= r.top {
            above = bar.rect.top;
        } else if bar.rect.top >= r.bottom {
            below = bar.rect.bottom;
        }
    }
    let top = if above >= height + 8. {
        above - height - 8.
    } else if below + height + 8. <= bounds.size.height {
        below + 8.
    } else {
        (r.top + 8.).min(bounds.size.height - height).max(0.)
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
    #[ivars = Display]
    pub struct Panel;
    impl Panel {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool { true }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            // AppKit 也会把移动事件交给第一响应者，冻结面板默认是第一响应者。
            if let Some(view) = self.contentView().and_then(|v| v.downcast::<FrozenView>().ok()) {
                view.hover_at(Some(event.locationInWindow()));
            }
        }

        #[unsafe(method(constrainFrameRect:toScreen:))]
        fn constrain_frame(&self, frame: NSRect, _: Option<&NSScreen>) -> NSRect {
            // 冻结画面需要覆盖完整屏幕，包括菜单栏和 Dock。
            frame
        }

        #[unsafe(method(cancelOperation:))]
        fn cancel_operation(&self, _: Option<&objc2::runtime::AnyObject>) {
            if let Some(view) = self.editing_view() {
                view.handle(Action::CancelText);
            } else {
                crate::app::end_session(self.mtm());
            }
        }

        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            // Esc 和确认键在文本系统消费前处理，普通回车、方向键和组合输入仍走原生分派。
            if event.r#type() == NSEventType::KeyDown
                && let Some(view) = self.editing_view()
                && view.input_key(event)
            {
                return;
            }
            // SAFETY: 其余事件按原签名交给 NSPanel 和当前第一响应者。
            unsafe { let _: () = msg_send![super(self), sendEvent: event]; }
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
            // Command 组合键会先经过 AppKit 的快捷键分派，可能不会到达 keyDown:。
            if let Some(view) = self.editing_view() {
                view.input_key(event)
            } else if self.isKeyWindow()
                && let Some(action @ (Action::Save | Action::Undo | Action::Redo)) = shortcut(event.keyCode(), event.modifierFlags()) {
                self.dispatch(event, action);
                true
            } else {
                // SAFETY: 将其余快捷键按原签名交由 NSPanel 处理。
                unsafe { msg_send![super(self), performKeyEquivalent: event] }
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if self.editing_view().is_some() {
                return;
            }
            if let Some(action) = shortcut(event.keyCode(), event.modifierFlags()) {
                self.dispatch(event, action);
            }
        }
    }
);

impl Panel {
    pub fn show(&self) {
        self.makeKeyAndOrderFront(None);
        if let Some(view) = self
            .contentView()
            .and_then(|v| v.downcast::<FrozenView>().ok())
        {
            view.hover_at(Some(self.mouseLocationOutsideOfEventStream()));
        }
    }

    pub fn dismiss(&self) {
        let dialog = self
            .contentView()
            .and_then(|view| view.downcast::<FrozenView>().ok())
            .and_then(|view| view.ivars().save_panel.take());
        self.orderOut(None);
        self.setContentView(None);
        self.close();
        if let Some(dialog) = dialog
            && dialog.isVisible()
        {
            // SAFETY: nil 等同于没有按钮发送者，只取消本次截图的保存框。
            unsafe { dialog.cancel(None) };
        }
    }

    fn editing_view(&self) -> Option<Retained<FrozenView>> {
        self.contentView()?
            .downcast::<FrozenView>()
            .ok()
            .filter(|view| view.ivars().editor.borrow().text_position().is_some())
    }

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

pub fn create(
    mtm: MainThreadMarker,
    image: Frame,
    display: Display,
    screen: &NSScreen,
    windows: WindowSnapshot,
) -> Retained<Panel> {
    let bounds = NSRect::new(NSPoint::ZERO, display.frame.size);
    let view = FrozenView::alloc(mtm).set_ivars(Frozen::new(image, windows));
    // SAFETY: 对两个子类调用对应父类的指定初始化方法，窗口生命周期由 Retained 管理。
    let view: Retained<FrozenView> = unsafe { msg_send![super(view), initWithFrame: bounds] };
    // SAFETY: 跟踪区的 owner 是持有它的视图，userInfo 为空。
    let tracking = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            bounds,
            NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::MouseMoved
                | NSTrackingAreaOptions::ActiveAlways
                | NSTrackingAreaOptions::InVisibleRect,
            Some(&view),
            None,
        )
    };
    view.addTrackingArea(&tracking);
    let panel = Panel::alloc(mtm).set_ivars(display);
    let panel: Retained<Panel> = unsafe {
        msg_send![super(panel),
        initWithContentRect: bounds, styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        backing: NSBackingStoreType::Buffered, defer: false, screen: screen]
    };
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
    panel.setHasShadow(false);
    panel.setBecomesKeyOnlyIfNeeded(false);
    panel.setHidesOnDeactivate(false);
    panel.setAcceptsMouseMovedEvents(true);
    panel.setCollectionBehavior(
        Behavior::CanJoinAllSpaces
            | Behavior::FullScreenAuxiliary
            | Behavior::Stationary
            | Behavior::IgnoresCycle,
    );
    panel.setLevel(NSScreenSaverWindowLevel);
    panel.setFrame_display(display.frame, false);
    panel.setContentView(Some(&view));
    panel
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

    pub(super) fn rgb(bitmap: &NSBitmapImageRep, x: isize, y: isize) -> [usize; 3] {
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
        assert_eq!(shortcut(0x06, Modifiers::Command), Some(Action::Undo));
        assert_eq!(
            shortcut(0x06, Modifiers::Command | Modifiers::Shift),
            Some(Action::Redo)
        );
        assert_eq!(shortcut(0x06, Modifiers::Shift), None);
        assert_eq!(
            shortcut(
                0x06,
                Modifiers::Command | Modifiers::Shift | Modifiers::Option
            ),
            None
        );
        assert_eq!(shortcut(0x06, none), None);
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
        let frame = Frozen::new(
            four_colors().CGImage().unwrap().into(),
            WindowSnapshot::default(),
        );
        frame.selection.set(selection);
        frame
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
    fn fullscreen_candidate_draws_all_four_edges_without_dimming_the_interior() {
        autoreleasepool(|_| {
            let bitmap = four_colors();
            let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap).unwrap();
            let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(10., 8.));
            let map = mapping(bounds, &bitmap.CGImage().unwrap());
            let frame = frozen(Selection::Empty);
            frame.update_hover(Some(Point::new(3., 3.)), map.overlay);
            let candidate = frame.candidate.get().unwrap();
            let cg = context.CGContext();
            draw_mask(&cg, bounds, Some(candidate));
            draw_border(&cg, bounds, candidate);

            assert_eq!(rgb(&bitmap, 3, 3), RED);
            for (x, y, source) in [(3, 0, RED), (3, 7, BLUE), (0, 3, RED), (9, 3, GREEN)] {
                assert_ne!(rgb(&bitmap, x, y), source, "edge pixel ({x}, {y})");
            }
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

                let shot = export::crop(&image, pixels, &[]).unwrap();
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
            let shot = export::crop(&image, pixels, &[]).unwrap();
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

#[cfg(test)]
mod annotation_tests;
