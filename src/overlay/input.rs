//! 临时原生编辑器。只在确认时读取纯文本，截图始终从原图和标注合成。
use super::*;
use crate::text;
use objc2_app_kit::{NSScrollView, NSTextInputClient, NSTextView};

pub(super) struct Input {
    host: Retained<NSView>,
    view: Retained<NSTextView>,
}

fn input_rect(area: Rect, bar: Rect, origin: Point) -> Rect {
    // 屏内工具栏不能被原生子视图挡住。边缘空间不足时仅移动输入框，保留标注锚点。
    let bottom = if bar.top >= area.top {
        area.bottom.min(bar.top)
    } else {
        area.bottom
    };
    let left = origin.x.min(area.right - 96.).max(area.left);
    let top = origin.y.min(bottom - 64.).max(area.top);
    Rect {
        left,
        top,
        right: area.right.min(left + 560.),
        bottom: bottom.min(top + 180.),
    }
}

impl FrozenView {
    pub(super) fn open_input(&self, position: Point) {
        let frozen = self.ivars();

        let bounds = self.bounds();
        let map = mapping(bounds, &frozen.image);
        let Some(pixels) = frozen.selection.get().pixels() else {
            return;
        };
        let Some(bar) = frozen.toolbar(map) else {
            return;
        };
        let area = map.logical_rect(pixels);
        let sx = map.image.0 as f64 / map.overlay.width;
        let sy = map.image.1 as f64 / map.overlay.height;
        let origin = Point::new(area.left + position.x / sx, area.top + position.y / sy);
        let frame = view_rect(bounds, input_rect(area, bar.rect, origin));
        let mtm = self.mtm();
        // 缩放宿主视图，内部的 TextKit 始终在与导出相同的像素空间排版。
        let host = NSView::initWithFrame(NSView::alloc(mtm), frame);
        let size = NSSize::new(frame.size.width * sx, frame.size.height * sy);
        host.setBoundsSize(size);
        host.setClipsToBounds(true);
        let document = NSRect::new(NSPoint::ZERO, size);
        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), document);
        scroll.setDrawsBackground(false);
        let view = NSTextView::initWithFrame(NSTextView::alloc(mtm), document);
        view.setRichText(false);
        view.setImportsGraphics(false);
        view.setUsesFontPanel(false);
        view.setAllowsUndo(true);
        view.setContinuousSpellCheckingEnabled(false);
        view.setAutomaticSpellingCorrectionEnabled(false);
        view.setAutomaticTextCompletionEnabled(false);
        view.setDrawsBackground(false);
        view.setTextContainerInset(NSSize::ZERO);
        view.setMinSize(size);
        view.setMaxSize(text::DOCUMENT_SIZE);
        view.setHorizontallyResizable(true);
        view.setVerticallyResizable(true);
        // SAFETY: initWithFrame: 创建的文本系统由 view 持有。请求 layoutManager 切换到 TextKit 1。
        unsafe {
            let _ = view.layoutManager();
            if let Some(container) = view.textContainer() {
                text::configure(&container);
            }
        }
        scroll.setDocumentView(Some(&view));
        host.addSubview(&scroll);
        self.addSubview(&host);
        frozen.input.replace(Some(Input { host, view }));
        if !frozen.style_input() {
            frozen.end_text(false);
            frozen.export_error.replace(Some("无法开始文字输入".into()));
        }
    }
}

impl Frozen {
    fn text_view(&self) -> Option<Retained<NSTextView>> {
        self.input.borrow().as_ref().map(|input| input.view.clone())
    }

    pub(super) fn draw_input_frame(&self, cg: &CGContext) {
        if let Some(input) = self.input.borrow().as_ref() {
            let frame = input.host.frame();
            CGContext::set_rgb_stroke_color(Some(cg), 0., 0., 0., 0.7);
            CGContext::stroke_rect_with_width(Some(cg), frame, 3.);
            CGContext::set_rgb_stroke_color(Some(cg), 0.2, 0.85, 1., 1.);
            CGContext::stroke_rect_with_width(Some(cg), frame, 1.);
        }
    }

    pub(super) fn style_input(&self) -> bool {
        let Some(view) = self.text_view() else {
            return false;
        };
        let (size, color) = {
            let editor = self.editor.borrow();
            (editor.font_size, editor.style.color)
        };
        if !view
            .window()
            .is_some_and(|window| window.makeFirstResponder(Some(&view)))
        {
            return false;
        }
        view.setFont(Some(&text::font(size)));
        let ink = text::ink(color);
        view.setTextColor(Some(&ink));
        view.setInsertionPointColor(Some(&ink));
        view.scrollRangeToVisible(view.selectedRange());
        true
    }

    pub(super) fn end_text(&self, confirm: bool) {
        let input = self.input.take();
        let content = input.and_then(|input| {
            let view = input.view;
            let content = confirm.then(|| {
                if view.hasMarkedText() {
                    view.unmarkText();
                }
                view.string().to_string()
            });
            let undo = view.undoManager();
            if let Some(window) = view.window() {
                window.makeFirstResponder(None);
            }
            if let Some(manager) = undo {
                // 截图面板单独持有的原生文字撤销栈不能跨输入框复用。
                manager.removeAllActions();
            }
            input.host.removeFromSuperview();
            content
        });
        self.editor.borrow_mut().end_text(content);
        self.pressed.set(None);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Key {
    Confirm,
    Cancel,
    SelectAll,
    Cut,
    Copy,
    Paste,
    Undo,
    Redo,
    BlockSave,
}

fn text_key(code: u16, flags: Modifiers) -> Option<Key> {
    let modifiers =
        flags & (Modifiers::Command | Modifiers::Control | Modifiers::Option | Modifiers::Shift);
    if code == 0x35 {
        return Some(Key::Cancel);
    }
    if modifiers == Modifiers::Command | Modifiers::Shift && code == 0x06 {
        return Some(Key::Redo);
    }
    if modifiers != Modifiers::Command {
        return None;
    }
    Some(match code {
        0x24 | 0x4c => Key::Confirm,
        0x00 => Key::SelectAll,
        0x07 => Key::Cut,
        0x08 => Key::Copy,
        0x09 => Key::Paste,
        0x06 => Key::Undo,
        0x01 => Key::BlockSave,
        _ => return None,
    })
}

impl FrozenView {
    // 菜单栏应用没有标准「编辑」菜单，直接把这些命令交给原生 first responder。
    pub(super) fn input_key(&self, event: &NSEvent) -> bool {
        let Some(view) = self.ivars().text_view() else {
            return false;
        };
        let Some(key) = text_key(event.keyCode(), event.modifierFlags()) else {
            return false;
        };
        match key {
            Key::Confirm | Key::Cancel => {
                if !event.isARepeat() {
                    self.handle(if key == Key::Confirm {
                        Action::ConfirmText
                    } else {
                        Action::CancelText
                    });
                }
            }
            // SAFETY: NSText 的标准编辑操作允许空 sender，输入框仅接收纯文本。
            Key::SelectAll => unsafe { view.selectAll(None) },
            Key::Copy => unsafe { view.copy(None) },
            Key::Cut => unsafe { view.cut(None) },
            Key::Paste => unsafe { view.pasteAsPlainText(None) },
            Key::Undo | Key::Redo => {
                view.breakUndoCoalescing();
                if let Some(manager) = view.undoManager() {
                    if key == Key::Undo && manager.canUndo() {
                        manager.undo();
                    } else if key == Key::Redo && manager.canRedo() {
                        manager.redo();
                    }
                }
            }
            Key::BlockSave => (),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_commands_leave_return_and_ime_input_to_appkit() {
        for code in [0x24, 0x4c] {
            assert_eq!(text_key(code, Modifiers::NumericPad), None);
            assert_eq!(text_key(code, Modifiers::Command), Some(Key::Confirm));
        }
        assert_eq!(text_key(0x31, Modifiers::empty()), None);
        assert_eq!(text_key(0x35, Modifiers::empty()), Some(Key::Cancel));
        assert_eq!(text_key(0x01, Modifiers::Command), Some(Key::BlockSave));
        assert_eq!(text_key(0x09, Modifiers::Command), Some(Key::Paste));
        assert_eq!(text_key(0x06, Modifiers::Command), Some(Key::Undo));
        assert_eq!(
            text_key(0x06, Modifiers::Command | Modifiers::Shift),
            Some(Key::Redo)
        );
    }
}
