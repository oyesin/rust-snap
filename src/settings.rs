use crate::{app, hotkey::Shortcut};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBackingStoreType, NSBezelStyle, NSButton, NSButtonCell,
    NSColor, NSEvent, NSEventModifierFlags as Flags, NSEventType, NSFocusRingType, NSTextField,
    NSTextFieldBezelStyle, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, ns_string};
use std::cell::{Cell, OnceCell, RefCell};

thread_local! {
    static WINDOW: RefCell<Option<Retained<SettingsWindow>>> = const { RefCell::new(None) };
}

pub fn open(mtm: MainThreadMarker) {
    let window = WINDOW.with_borrow(Clone::clone).unwrap_or_else(|| {
        let window = SettingsWindow::new(mtm);
        WINDOW.set(Some(window.clone()));
        window
    });
    if !window.isVisible() {
        window.reset();
        window.center();
    }
    // 菜单栏操作时其他应用可能仍处于活动状态，先将设置窗口带到前方。
    window.orderFrontRegardless();
    window.makeKeyAndOrderFront(None);
    NSApplication::sharedApplication(mtm).activate();
}

pub fn close() {
    if let Some(window) = WINDOW.take() {
        window.close();
    }
}

// Carbon 可先于 AppKit 消费当前全局快捷键。仅在录制框有焦点时用它填写候选值。
pub fn record_active(shortcut: Shortcut) -> bool {
    let window = WINDOW.with_borrow(Clone::clone);
    if let Some(window) = window.filter(|window| window.is_recording()) {
        window.set_candidate(shortcut);
        true
    } else {
        false
    }
}

define_class!(
    #[unsafe(super(NSTextField))]
    #[name = "RustSnapShortcutRecorder"]
    #[thread_kind = MainThreadOnly]
    struct Recorder;

    impl Recorder {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool { true }

        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            self.setKeyboardFocusRingNeedsDisplayInRect(self.bounds());
            true
        }

        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool {
            self.setKeyboardFocusRingNeedsDisplayInRect(self.bounds());
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _: &NSEvent) {
            if let Some(window) = self.window() {
                window.makeFirstResponder(Some(self));
            }
        }
    }
);

struct Controls {
    recorder: Retained<Recorder>,
    current: Retained<NSTextField>,
    status: Retained<NSTextField>,
    confirm: Retained<NSButton>,
    candidate: Cell<Option<Shortcut>>,
}

define_class!(
    #[unsafe(super(NSWindow))]
    #[name = "RustSnapSettingsWindow"]
    #[thread_kind = MainThreadOnly]
    #[ivars = OnceCell<Controls>]
    struct SettingsWindow;

    impl SettingsWindow {
        #[unsafe(method(restoreDefault:))]
        fn restore_default(&self, _: &AnyObject) {
            self.makeFirstResponder(None);
            self.set_candidate(Shortcut::DEFAULT);
        }

        #[unsafe(method(confirmShortcut:))]
        fn confirm(&self, _: &AnyObject) { self.apply(); }

        #[unsafe(method(cancelSettings:))]
        fn cancel(&self, _: &AnyObject) { self.close(); }

        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            if self.record_event(event) {
                return;
            }
            // SAFETY: 将其余事件按原签名交还给 NSWindow。
            unsafe { let _: () = msg_send![super(self), sendEvent: event]; }
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
            if self.record_event(event) {
                return true.into();
            }
            if self.isKeyWindow() && event.r#type() == NSEventType::KeyDown && event.keyCode() == 0x0d && event.modifierFlags() & Self::MODIFIERS == Flags::Command {
                self.close();
                return true.into();
            }
            // SAFETY: 原生按钮和窗口继续处理其余等效键。
            unsafe { msg_send![super(self), performKeyEquivalent: event] }
        }
    }
);

impl SettingsWindow {
    const MODIFIERS: Flags = Flags::Control
        .union(Flags::Option)
        .union(Flags::Shift)
        .union(Flags::Command);

    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let allocated = Self::alloc(mtm).set_ivars(OnceCell::new());
        // SAFETY: 使用 NSWindow 的指定初始化方法，窗口由线程局部变量持有。
        let window: Retained<Self> = unsafe {
            msg_send![super(allocated), initWithContentRect: rect(0., 0., 492., 254.),
                styleMask: NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
                backing: NSBackingStoreType::Buffered, defer: false]
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(ns_string!("RustSnap 设置"));
        let content = window.contentView().expect("NSWindow content view");

        let heading = NSTextField::labelWithString(ns_string!("截图快捷键"), mtm);
        heading.setFrame(rect(24., 214., 444., 21.));
        let current = NSTextField::labelWithString(ns_string!(""), mtm);
        current.setFrame(rect(24., 187., 444., 20.));
        let recorder: Retained<Recorder> =
            unsafe { msg_send![Recorder::alloc(mtm), initWithFrame: rect(24., 148., 444., 30.)] };
        recorder.setBezeled(true);
        recorder.setFocusRingType(NSFocusRingType::Exterior);
        recorder.setBezelStyle(NSTextFieldBezelStyle::RoundedBezel);
        recorder.setEditable(false);
        recorder.setSelectable(false);
        recorder.setDrawsBackground(true);
        recorder.setUsesSingleLineMode(true);
        recorder.setAccessibilityLabel(Some(ns_string!("录制截图快捷键")));

        let hint =
            NSTextField::labelWithString(ns_string!("点击输入框后按下组合键，再点「确认」。"), mtm);
        hint.setFrame(rect(24., 122., 444., 18.));
        hint.setTextColor(Some(&NSColor::secondaryLabelColor()));
        let status = NSTextField::wrappingLabelWithString(ns_string!(""), mtm);
        status.setFrame(rect(24., 53., 444., 64.));

        let restore = window.button(
            ns_string!("恢复默认"),
            sel!(restoreDefault:),
            rect(20., 14., 102., 30.),
        );
        let cancel = window.button(
            ns_string!("取消"),
            sel!(cancelSettings:),
            rect(306., 14., 78., 30.),
        );
        cancel.setKeyEquivalent(ns_string!("\u{1b}"));
        let confirm = window.button(
            ns_string!("确认"),
            sel!(confirmShortcut:),
            rect(388., 14., 84., 30.),
        );
        confirm.setKeyEquivalent(ns_string!("\r"));
        if let Some(cell) = confirm
            .cell()
            .and_then(|cell| cell.downcast::<NSButtonCell>().ok())
        {
            window.setDefaultButtonCell(Some(&cell));
        }

        for label in [&heading, &current, &hint, &status] {
            content.addSubview(label);
        }
        content.addSubview(&recorder);
        for button in [&restore, &cancel, &confirm] {
            content.addSubview(button);
        }
        window.recalculateKeyViewLoop();
        window.ivars().get_or_init(|| Controls {
            recorder,
            current,
            status,
            confirm,
            candidate: Cell::new(None),
        });
        window
    }

    fn button(&self, title: &NSString, action: Sel, frame: NSRect) -> Retained<NSButton> {
        // SAFETY: Target 是持有按钮的窗口，选择子接收一个 sender。
        let button = unsafe {
            NSButton::buttonWithTitle_target_action(title, Some(self), Some(action), self.mtm())
        };
        button.setBezelStyle(NSBezelStyle::Push);
        button.setFrame(frame);
        button
    }

    fn controls(&self) -> &Controls {
        self.ivars().get().expect("settings controls")
    }

    fn reset(&self) {
        let (active, warning) = app::shortcut_status();
        let controls = self.controls();
        let current = active.map_or_else(|| "未启用".to_owned(), Shortcut::label);
        controls
            .current
            .setStringValue(&NSString::from_str(&format!("当前快捷键：{current}")));
        controls.candidate.set(active);
        controls.recorder.setStringValue(&NSString::from_str(
            &active.map_or_else(|| "点击录制快捷键".to_owned(), Shortcut::label),
        ));
        controls.confirm.setEnabled(active.is_some());
        self.status(warning.as_deref().unwrap_or(""), warning.is_some());
        self.makeFirstResponder(None);
    }

    fn is_recording(&self) -> bool {
        self.isVisible()
            && self.isKeyWindow()
            && NSApplication::sharedApplication(self.mtm()).isActive()
            && self
                .firstResponder()
                .is_some_and(|responder| responder.downcast::<Recorder>().is_ok())
    }

    fn record_event(&self, event: &NSEvent) -> bool {
        if event.r#type() != NSEventType::KeyDown || !self.is_recording() {
            return false;
        }
        let code = event.keyCode();
        let flags = event.modifierFlags();
        let modifiers = flags & Self::MODIFIERS;
        if event.isARepeat() {
            return true;
        }
        match (code, modifiers) {
            (0x35, flags) if flags.is_empty() => self.close(),
            (0x24 | 0x4c, flags) if flags.is_empty() => self.apply(),
            (0x30, flags) if flags.is_empty() => self.selectNextKeyView(None),
            (0x30, flags) if flags == Flags::Shift => self.selectPreviousKeyView(None),
            _ => match Shortcut::from_event(code, flags) {
                Ok(shortcut) => self.set_candidate(shortcut),
                Err(error) => {
                    let controls = self.controls();
                    controls.candidate.set(None);
                    controls.confirm.setEnabled(false);
                    controls
                        .recorder
                        .setStringValue(ns_string!("请按下其他组合键"));
                    self.status(error, true);
                }
            },
        }
        true
    }

    fn apply(&self) {
        if let Some(shortcut) = self.controls().candidate.get() {
            match app::apply_shortcut(self.mtm(), shortcut) {
                Ok(()) => self.close(),
                Err(error) => self.status(&error, true),
            }
        }
    }

    fn set_candidate(&self, shortcut: Shortcut) {
        let controls = self.controls();
        controls.candidate.set(Some(shortcut));
        controls
            .recorder
            .setStringValue(&NSString::from_str(&shortcut.label()));
        controls.confirm.setEnabled(true);
        self.status("确认后立即生效。", false);
    }

    fn status(&self, message: &str, error: bool) {
        let status = &self.controls().status;
        let color = if error {
            NSColor::systemRedColor()
        } else {
            NSColor::secondaryLabelColor()
        };
        status.setTextColor(Some(&color));
        status.setStringValue(&NSString::from_str(message));
    }
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}
