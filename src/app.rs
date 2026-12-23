use crate::{
    capture,
    display::Display,
    hotkey::{HotKey, Shortcut},
    overlay::{self, Panel},
    preferences::Preferences,
    settings,
    window_detection::WindowSnapshot,
};
use dispatch2::DispatchQueue;
use objc2::{
    AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::AnyObject,
    sel,
};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSApplicationActivationPolicy,
    NSApplicationDidChangeScreenParametersNotification, NSApplicationWillTerminateNotification,
    NSImage, NSMenu, NSStatusBar, NSVariableStatusItemLength,
};
use objc2_foundation::{NSData, NSNotification, NSNotificationCenter, NSObject, ns_string};
use std::cell::RefCell;

#[derive(Default)]
enum State<T> {
    #[default]
    Idle,
    Capturing {
        id: u64,
        display: Display,
    },
    OverlayVisible {
        window: T,
        display: Display,
    },
}

#[derive(Default)]
struct Session<T> {
    serial: u64,
    state: State<T>,
}

impl<T> Session<T> {
    fn begin(&mut self, display: Display) -> Option<u64> {
        if !matches!(self.state, State::Idle) {
            return None;
        }
        self.serial += 1;
        self.state = State::Capturing {
            id: self.serial,
            display,
        };
        Some(self.serial)
    }

    fn pending(&self, id: u64) -> Option<Display> {
        match self.state {
            State::Capturing {
                id: current,
                display,
            } if current == id => Some(display),
            _ => None,
        }
    }

    fn target(&self) -> Option<Display> {
        match self.state {
            State::Idle => None,
            State::Capturing { display, .. } | State::OverlayVisible { display, .. } => {
                Some(display)
            }
        }
    }

    fn complete(&mut self, id: u64, result: Result<T, String>) -> Result<Option<T>, String>
    where
        T: Clone,
    {
        let Some(display) = self.pending(id) else {
            return Ok(None);
        };
        match result {
            Ok(window) => {
                self.state = State::OverlayVisible {
                    window: window.clone(),
                    display,
                };
                Ok(Some(window))
            }
            Err(error) => {
                self.reset();
                Err(error)
            }
        }
    }

    fn reset(&mut self) -> Option<T> {
        match std::mem::take(&mut self.state) {
            State::OverlayVisible { window, .. } => Some(window),
            _ => None,
        }
    }
}

thread_local! {
    static SESSION: RefCell<Session<Retained<Panel>>> = const {RefCell::new(Session{serial:0,state:State::Idle})};
    static HOTKEY: RefCell<Option<HotKey>> = const {RefCell::new(None)};
    static PREFERENCES: RefCell<Option<Preferences>> = const {RefCell::new(None)};
    static HOTKEY_WARNING: RefCell<Option<String>> = const {RefCell::new(None)};
}

fn initialize_hotkey(mtm: MainThreadMarker) {
    let mut warnings = Vec::new();
    let saved = match Preferences::open() {
        Ok(preferences) => {
            let saved = preferences.load();
            PREFERENCES.set(Some(preferences));
            match saved {
                Ok(saved) => saved,
                Err(error) => {
                    warnings.push(error.to_owned());
                    None
                }
            }
        }
        Err(error) => {
            warnings.push(error.to_owned());
            None
        }
    };

    match HotKey::install(mtm) {
        Ok(mut hotkey) => {
            if let Some(saved) = saved.filter(|saved| *saved != Shortcut::DEFAULT)
                && let Err(error) = hotkey.update(saved)
            {
                warnings.push(error);
            }
            if hotkey.active().is_none()
                && let Err(error) = hotkey.update(Shortcut::DEFAULT)
            {
                warnings.push(error);
            }
            HOTKEY.set(Some(hotkey));
        }
        Err(error) => warnings.push(error),
    }
    if !warnings.is_empty() {
        let warning = warnings.join("\n");
        eprintln!("RustSnap：{warning}");
        HOTKEY_WARNING.set(Some(warning));
    }
}

pub fn shortcut_status() -> (Option<Shortcut>, Option<String>) {
    (
        HOTKEY.with_borrow(|hotkey| hotkey.as_ref().and_then(HotKey::active)),
        HOTKEY_WARNING.with_borrow(Clone::clone),
    )
}

pub fn apply_shortcut(mtm: MainThreadMarker, shortcut: Shortcut) -> Result<(), String> {
    PREFERENCES.with_borrow_mut(|preferences| {
        if preferences.is_none() {
            *preferences = Some(Preferences::open()?);
        }
        HOTKEY.with_borrow_mut(|hotkey| {
            if hotkey.is_none() {
                *hotkey = Some(HotKey::install(mtm)?);
            }
            hotkey.as_mut().unwrap().update(shortcut)
        })?;
        preferences.as_ref().unwrap().save(shortcut);
        HOTKEY_WARNING.set(None);
        Ok(())
    })
}

pub fn hotkey_pressed(mtm: MainThreadMarker, id: u32) {
    if let Some(shortcut) = HOTKEY.with_borrow(|hotkey| hotkey.as_ref()?.matching(id))
        && !settings::record_active(shortcut)
    {
        start(mtm);
    }
}

pub fn start(mtm: MainThreadMarker) {
    if SESSION.with_borrow(|session| session.target().is_some()) {
        return;
    }
    let display = match Display::under_pointer(mtm) {
        Ok(display) => display,
        Err(error) => {
            eprintln!("RustSnap：{error}");
            return;
        }
    };
    let Some(id) = SESSION.with_borrow_mut(|session| session.begin(display)) else {
        return;
    };
    // ScreenCaptureKit 的异步结果由工作线程等待，主线程仍能处理退出。
    let task = std::thread::Builder::new().spawn(move || {
        let result = autoreleasepool(|_| capture::display_image(display.id, display.pixels));
        DispatchQueue::main().exec_async(move || {
            finish(MainThreadMarker::new().unwrap(), id, result);
        });
    });
    if let Err(error) = task {
        finish(mtm, id, Err(format!("无法启动截图线程：{error}")));
    }
}

fn finish(mtm: MainThreadMarker, id: u64, result: Result<capture::Frame, String>) {
    let Some(display) = SESSION.with_borrow(|session| session.pending(id)) else {
        return;
    };
    let result = result.and_then(|image| {
        let screen = display.current_screen(mtm)?;
        let windows = WindowSnapshot::capture(display);
        let window = overlay::create(mtm, image, display, &screen, windows);
        display.current_screen(mtm)?;
        Ok(window)
    });
    // AppKit 可能重入，创建及显示窗口时不持有 RefCell 借用。
    match SESSION.with_borrow_mut(|session| session.complete(id, result)) {
        Ok(Some(window)) => window.show(),
        Ok(None) => (),
        Err(error) => eprintln!("RustSnap：{error}"),
    }
}

pub fn end_session(_: MainThreadMarker) {
    if let Some(window) = SESSION.with_borrow_mut(Session::reset) {
        window.dismiss();
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "RustSnapActions"]
    #[thread_kind = MainThreadOnly]
    struct Actions;

    impl Actions {
        #[unsafe(method(capture:))]
        fn capture(&self, _: &AnyObject) { start(self.mtm()); }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _: &AnyObject) { settings::open(self.mtm()); }

        #[unsafe(method(screenParametersChanged:))]
        fn screen_parameters_changed(&self, _: &NSNotification) {
            if let Some(display) = SESSION.with_borrow(Session::target)
                && let Err(error) = display.current_screen(self.mtm())
            {
                end_session(self.mtm());
                eprintln!("RustSnap：已取消截图，{error}");
            }
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _: &AnyObject) {
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }

        #[unsafe(method(willTerminate:))]
        fn will_terminate(&self, _: &NSNotification) {
            shutdown(self.mtm());
        }
    }
);

// terminate: 通常直接结束进程，不能只依靠 run 返回后的清理。
fn shutdown(mtm: MainThreadMarker) {
    HOTKEY.take();
    // 先使在途采集失效，迟到的回调无法再创建遮罩。
    end_session(mtm);
    crate::pin::PinManager::close_all();
    settings::close();
    PREFERENCES.take();
    HOTKEY_WARNING.take();
}

pub fn run() -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("AppKit 必须在主线程启动")?;
    autoreleasepool(|_| {
        let app = NSApplication::sharedApplication(mtm);
        // LSUIElement 已让打包版本处于 Accessory 模式，只有开发入口需要切换。
        if app.activationPolicy() != NSApplicationActivationPolicy::Accessory
            && !app.setActivationPolicy(NSApplicationActivationPolicy::Accessory)
        {
            return Err("无法设置菜单栏应用模式".into());
        }
        let status =
            NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let button = status.button(mtm).ok_or("无法创建菜单栏按钮")?;
        let data = NSData::with_bytes(include_bytes!("../assets/StatusTemplate.svg"));
        let icon = NSImage::initWithData(NSImage::alloc(), &data).ok_or("无法读取菜单栏图标")?;
        icon.setTemplate(true);
        button.setImage(Some(&icon));
        button.setToolTip(Some(ns_string!("RustSnap")));
        button.setAccessibilityLabel(Some(ns_string!("RustSnap")));
        let menu = NSMenu::new(mtm);
        // SAFETY: Actions 无自定义字段，继承 NSObject.init。弱引用的 target 在 run 期间由局部变量持有。
        let actions: Retained<Actions> = unsafe { msg_send![Actions::alloc(mtm), init] };
        for (title, action) in [
            (ns_string!("截图"), sel!(capture:)),
            (ns_string!("设置…"), sel!(openSettings:)),
            (ns_string!("退出"), sel!(quit:)),
        ] {
            // SAFETY: 选择子均对应 Actions 上接收一个菜单项的实例方法。
            unsafe {
                menu.addItemWithTitle_action_keyEquivalent(title, Some(action), ns_string!(""))
                    .setTarget(Some(&actions));
            }
        }
        status.setMenu(Some(&menu));
        initialize_hotkey(mtm);
        let notifications = NSNotificationCenter::defaultCenter();
        // SAFETY: 该 AppKit 通知在主线程分派，选择子接收一个通知对象。
        unsafe {
            notifications.addObserver_selector_name_object(
                &actions,
                sel!(screenParametersChanged:),
                Some(NSApplicationDidChangeScreenParametersNotification),
                Some(&app),
            );
            notifications.addObserver_selector_name_object(
                &actions,
                sel!(willTerminate:),
                Some(NSApplicationWillTerminateNotification),
                Some(&app),
            );
        }
        app.run();
        unsafe { notifications.removeObserver(&actions) };
        shutdown(mtm);
        NSStatusBar::systemStatusBar().removeStatusItem(&status);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    fn display(id: u32) -> Display {
        Display {
            id,
            frame: NSRect::new(NSPoint::new(-1920., 0.), NSSize::new(1920., 1080.)),
            pixels: (3840, 2160),
            backing_scale: 2.,
        }
    }

    #[test]
    fn repeated_sessions_block_duplicates_and_release_overlay() {
        let mut session = Session::<usize>::default();
        for i in 0..10 {
            let target = display(42 + i as u32);
            let id = session.begin(target).unwrap();
            assert!(session.begin(display(900)).is_none());
            assert_eq!(session.pending(id), Some(target));
            assert_eq!(session.complete(id, Ok(i)), Ok(Some(i)));
            assert_eq!(session.pending(id), None);
            assert_eq!(session.target(), Some(target));
            assert!(session.begin(display(900)).is_none());
            assert_eq!(session.reset(), Some(i));
        }
    }

    #[test]
    fn cancelled_capture_cannot_replace_next_session() {
        let mut session = Session::<()>::default();
        let old = session.begin(display(42)).unwrap();
        assert!(session.reset().is_none());
        assert_eq!(session.pending(old), None);
        let new = session.begin(display(7)).unwrap();
        assert_eq!(session.pending(old), None);
        assert_eq!(session.complete(old, Ok(())), Ok(None));
        assert_eq!(session.pending(new), Some(display(7)));
    }

    #[test]
    fn failed_capture_allows_retry() {
        let mut session = Session::<()>::default();
        let id = session.begin(display(42)).unwrap();
        assert!(session.complete(id, Err("failed".into())).is_err());
        assert!(session.begin(display(42)).is_some());
    }
}
