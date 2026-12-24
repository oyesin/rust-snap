use crate::{
    clipboard,
    export::{self, Screenshot},
};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
    rc::Retained, runtime::AnyObject, sel,
};
use objc2_app_kit::{
    NSBackingStoreType, NSBitmapImageRep, NSEvent, NSEventModifierFlags as Modifiers,
    NSFloatingWindowLevel, NSGraphicsContext, NSMenu, NSPanel, NSSavePanel, NSView,
    NSWindowAnimationBehavior, NSWindowCollectionBehavior as Behavior, NSWindowStyleMask,
};
use objc2_core_graphics::{CGContext, CGImage};
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize, ns_string};
use std::cell::RefCell;

// CanJoinAllApplications 自 macOS 13 起可用，覆盖 RustSnap 支持的 macOS 14+。
// 两个标志分别让钉图加入所有桌面 Space 和其他应用的全屏 Space。
const PIN_COLLECTION_BEHAVIOR: Behavior =
    Behavior::CanJoinAllSpaces.union(Behavior::CanJoinAllApplications);

pub struct PinManager {
    windows: Vec<Retained<PinWindow>>,
}

thread_local! {
    static PINS: RefCell<PinManager> = const { RefCell::new(PinManager { windows: Vec::new() }) };
}

impl PinManager {
    fn register(window: &PinWindow) {
        PINS.with_borrow_mut(|pins| pins.windows.push(window.retain()));
    }

    fn remove(window: &PinWindow) {
        PINS.with_borrow_mut(|pins| pins.windows.retain(|w| !std::ptr::eq(&**w, window)));
    }

    pub fn close_all() {
        let windows = PINS.with_borrow_mut(|pins| std::mem::take(&mut pins.windows));
        for window in windows {
            window.close();
        }
    }
}

fn closes_pin(is_key: bool, code: u16, flags: Modifiers, repeat: bool) -> bool {
    let modifiers = flags & (Modifiers::DeviceIndependentFlagsMask & !Modifiers::CapsLock);
    is_key && !repeat && code == 0x0d && modifiers == Modifiers::Command // kVK_ANSI_W
}

define_class!(
    #[unsafe(super(NSPanel))]
    #[name = "RustSnapPinWindow"]
    #[thread_kind = MainThreadOnly]
    struct PinWindow;

    impl PinWindow {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool { true }

        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
            if closes_pin(self.isKeyWindow(), event.keyCode(), event.modifierFlags(), event.isARepeat()) {
                self.close();
                true
            } else {
                // SAFETY: 其余快捷键按原签名交给 NSPanel。
                unsafe { msg_send![super(self), performKeyEquivalent: event] }
            }
        }

        #[unsafe(method(close))]
        fn close_pin(&self) {
            let _keep_alive = self.retain();
            PinManager::remove(self);
            // 即使 AppKit 暂时保留窗口，也立即解除对图像视图的引用。
            self.setContentView(None);
            // SAFETY: 调用 NSPanel 的同名无参方法，窗口不在 close 中自行释放。
            unsafe { msg_send![super(self), close] }
        }
    }
);

struct PinImage {
    shot: Screenshot,
    display: Retained<CGImage>,
    logical: NSSize,
}

define_class!(
    #[unsafe(super(NSView))]
    #[name = "RustSnapPinView"]
    #[thread_kind = MainThreadOnly]
    #[ivars = PinImage]
    struct PinView;

    impl PinView {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _: Option<&NSEvent>) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _: NSRect) {
            if let Some(context) = NSGraphicsContext::currentContext() {
                CGContext::draw_image(Some(&context.CGContext()), self.bounds(), Some(&self.ivars().display));
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if event.clickCount() == 2 {
                self.retain().copy_image(true);
                return;
            }
            if let Some(window) = self.window() {
                window.makeKeyWindow();
                window.performWindowDragWithEvent(event);
            }
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll(&self, event: &NSEvent) {
            let Some(window) = self.window() else { return };
            let Some(screen) = window.screen() else { return };
            let delta = event.scrollingDeltaY();
            if delta == 0. || !delta.is_finite() { return; }
            let rate = if event.hasPreciseScrollingDeltas() { 0.005 } else { 0.1 };
            let frame = window.frame();
            let scale = frame.size.width / self.ivars().logical.width * (delta * rate).exp();
            let next = placement(self.ivars().logical, frame, screen.visibleFrame(), scale);
            self.setNeedsDisplay(true);
            window.setFrame_display(next, true);
        }

        #[unsafe(method(copyPin:))]
        fn copy_pin(&self, _: &AnyObject) {
            self.copy_image(false);
        }

        #[unsafe(method(savePin:))]
        fn save_pin(&self, _: &AnyObject) {
            let view = self.retain();
            let mtm = self.mtm();
            let panel = NSSavePanel::savePanel(mtm);
            if let Err(error) = export::save_from_panel(mtm, &panel, &view.ivars().shot, || true) {
                eprintln!("RustSnap：保存钉图失败：{error}");
            }
        }

        #[unsafe(method(closePin:))]
        fn close_pin(&self, _: &AnyObject) {
            let view = self.retain();
            if let Some(window) = view.window() { window.close(); }
        }
    }
);

impl PinView {
    fn copy_image(&self, close_on_success: bool) {
        match clipboard::copy(self.mtm(), &self.ivars().shot) {
            Ok(()) if close_on_success => {
                if let Some(window) = self.window() {
                    window.close();
                }
            }
            Ok(()) => (),
            Err(error) => eprintln!("RustSnap：复制钉图失败：{error}"),
        }
    }
}

// 按初始逻辑宽高计算每次缩放，避免累积窗口边界取整误差。
fn placement(base: NSSize, current: NSRect, visible: NSRect, scale: f64) -> NSRect {
    let fit = (visible.size.width / base.width).min(visible.size.height / base.height);
    let minimum = (48. / base.width.max(base.height))
        .max(12. / base.width.min(base.height))
        .min(1.);
    let scale = scale.max(minimum).min(fit);
    let size = NSSize::new(base.width * scale, base.height * scale);
    let position = |start: f64, old: f64, new: f64, edge: f64, length: f64| {
        (start + (old - new) / 2.).clamp(edge, edge + (length - new).max(0.))
    };
    NSRect::new(
        NSPoint::new(
            position(
                current.origin.x,
                current.size.width,
                size.width,
                visible.origin.x,
                visible.size.width,
            ),
            position(
                current.origin.y,
                current.size.height,
                size.height,
                visible.origin.y,
                visible.size.height,
            ),
        ),
        size,
    )
}

pub fn show(
    mtm: MainThreadMarker,
    shot: Screenshot,
    selection: NSRect,
    visible: NSRect,
) -> Result<(), String> {
    let frame = placement(selection.size, selection, visible, 1.);
    // 从最终 PNG 解码，避免 CGImage 子图间接持有整张屏幕截图。
    let display =
        NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &NSData::with_bytes(&shot.png))
            .and_then(|bitmap| bitmap.CGImage())
            .ok_or("无法解码钉图")?;
    let view = PinView::alloc(mtm).set_ivars(PinImage {
        shot,
        display,
        logical: selection.size,
    });
    // SAFETY: 分别使用 NSView 和 NSPanel 的指定初始化方法，窗口所有权由管理器持有。
    let view: Retained<PinView> =
        unsafe { msg_send![super(view), initWithFrame: NSRect::new(NSPoint::ZERO, frame.size)] };
    let window: Retained<PinWindow> = unsafe {
        msg_send![PinWindow::alloc(mtm), initWithContentRect: frame,
            styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            backing: NSBackingStoreType::Buffered, defer: false]
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setHidesOnDeactivate(false);
    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
    window.setLevel(NSFloatingWindowLevel);
    window.setCollectionBehavior(PIN_COLLECTION_BEHAVIOR);
    let menu = NSMenu::new(mtm);
    for (title, action) in [
        (ns_string!("复制图片"), sel!(copyPin:)),
        (ns_string!("保存图片"), sel!(savePin:)),
        (ns_string!("关闭钉图"), sel!(closePin:)),
    ] {
        // SAFETY: 菜单项弱引用持有该菜单的视图，三个方法均接收一个菜单项。
        unsafe {
            menu.addItemWithTitle_action_keyEquivalent(title, Some(action), ns_string!(""))
                .setTarget(Some(&view));
        }
    }
    unsafe { view.setMenu(Some(&menu)) };
    window.setContentView(Some(&view));
    PinManager::register(&window);
    // 首次显示只调整窗口顺序，键盘焦点由正常的事件处理决定。
    window.orderFrontRegardless();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_joins_desktop_spaces_and_other_apps_full_screen_spaces() {
        assert!(PIN_COLLECTION_BEHAVIOR.contains(Behavior::CanJoinAllSpaces));
        assert!(PIN_COLLECTION_BEHAVIOR.contains(Behavior::CanJoinAllApplications));
        assert!(!PIN_COLLECTION_BEHAVIOR.intersects(
            Behavior::MoveToActiveSpace
                | Behavior::Primary
                | Behavior::Auxiliary
                | Behavior::FullScreenPrimary
                | Behavior::FullScreenAuxiliary
                | Behavior::FullScreenNone
        ));
    }

    #[test]
    fn command_w_only_closes_the_key_pin_once() {
        let command = Modifiers::Command;
        assert!(closes_pin(true, 0x0d, command, false));
        assert!(closes_pin(true, 0x0d, command | Modifiers::CapsLock, false));
        assert!(!closes_pin(false, 0x0d, command, false));
        assert!(!closes_pin(true, 0x0d, command, true));
        assert!(!closes_pin(true, 0x01, command, false)); // Command + S
        assert!(!closes_pin(true, 0x0d, Modifiers::empty(), false));
        for extra in [
            Modifiers::Shift,
            Modifiers::Option,
            Modifiers::Control,
            Modifiers::Function,
        ] {
            assert!(!closes_pin(true, 0x0d, command | extra, false));
        }
    }

    #[test]
    fn initial_pin_stays_inside_the_source_displays_visible_frame() {
        for origin in [
            NSPoint::new(-1920., -80.),
            NSPoint::new(1728., 0.),
            NSPoint::new(0., -1080.),
        ] {
            let visible = NSRect::new(origin, NSSize::new(1920., 1050.));
            let selection = NSRect::new(
                NSPoint::new(origin.x - 1., origin.y + 1000.),
                NSSize::new(400., 300.),
            );
            let pin = placement(selection.size, selection, visible, 1.);
            assert_eq!(pin.origin, NSPoint::new(origin.x, origin.y + 750.));
            assert_eq!(pin.size, selection.size);
        }
    }

    #[test]
    fn fit_and_zoom_preserve_aspect_and_keep_visible() {
        let visible = NSRect::new(NSPoint::new(-20., 40.), NSSize::new(1000., 600.));
        let base = NSSize::new(400., 200.);
        let original = NSRect::new(NSPoint::new(50., 60.), base);
        assert_eq!(placement(base, original, visible, 1.), original);
        let small = placement(base, original, visible, 0.);
        assert_eq!(small.size, NSSize::new(48., 24.));
        assert_eq!(placement(base, small, visible, 1.), original);
        let oversized = NSRect::new(NSPoint::new(-200., -100.), NSSize::new(2000., 1000.));
        let fit = placement(oversized.size, oversized, visible, 1.);
        assert_eq!(fit.size, NSSize::new(1000., 500.));
        assert_eq!(fit.origin, NSPoint::new(-20., 140.));
        let thin = NSSize::new(800., 16.);
        assert_eq!(placement(thin, original, visible, 0.).size.height, 12.);
    }
}
