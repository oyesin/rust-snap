use crate::{
    capture,
    hotkey::HotKey,
    overlay::{self, Panel},
};
use dispatch2::DispatchQueue;
use objc2::{
    MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::AnyObject,
    sel,
};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSMenu, NSStatusBar, NSVariableStatusItemLength,
};
use objc2_foundation::{NSObject, ns_string};
use std::cell::RefCell;

#[derive(Default)]
enum State<T> {
    #[default]
    Idle,
    Capturing(u64),
    OverlayVisible(T),
}

#[derive(Default)]
struct Session<T> {
    serial: u64,
    state: State<T>,
}

impl<T> Session<T> {
    fn begin(&mut self) -> Option<u64> {
        if !matches!(self.state, State::Idle) {
            return None;
        }
        self.serial += 1;
        self.state = State::Capturing(self.serial);
        Some(self.serial)
    }

    fn pending(&self, id: u64) -> bool {
        matches!(self.state, State::Capturing(current) if current == id)
    }

    fn complete(&mut self, id: u64, result: Result<T, String>) -> Result<Option<T>, String>
    where
        T: Clone,
    {
        if !self.pending(id) {
            return Ok(None);
        }
        match result {
            Ok(window) => {
                self.state = State::OverlayVisible(window.clone());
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
            State::OverlayVisible(window) => Some(window),
            _ => None,
        }
    }
}

thread_local! {
    static SESSION: RefCell<Session<Retained<Panel>>> = const {RefCell::new(Session{serial:0,state:State::Idle})};
    static HOTKEY: RefCell<Option<HotKey>> = const {RefCell::new(None)};
}

pub fn start(mtm: MainThreadMarker) {
    let Some(id) = SESSION.with_borrow_mut(Session::begin) else {
        return;
    };
    // ScreenCaptureKit 的异步结果由工作线程等待，主线程仍能处理退出。
    let task = std::thread::Builder::new().spawn(move || {
        let result = autoreleasepool(|_| capture::main_display());
        DispatchQueue::main().exec_async(move || {
            finish(MainThreadMarker::new().unwrap(), id, result);
        });
    });
    if let Err(error) = task {
        finish(mtm, id, Err(format!("无法启动截图线程：{error}")));
    }
}

fn finish(mtm: MainThreadMarker, id: u64, result: Result<capture::Frame, String>) {
    if !SESSION.with_borrow(|session| session.pending(id)) {
        return;
    }
    let result = result.and_then(|image| overlay::create(mtm, image));
    // AppKit 可能重入，创建及显示窗口时不持有 RefCell 借用。
    match SESSION.with_borrow_mut(|session| session.complete(id, result)) {
        Ok(Some(window)) => window.makeKeyAndOrderFront(None),
        Ok(None) => (),
        Err(error) => eprintln!("RustSnap：{error}"),
    }
}

pub fn end_session(_: MainThreadMarker) {
    if let Some(window) = SESSION.with_borrow_mut(Session::reset) {
        window.orderOut(None);
        window.setContentView(None);
        window.close();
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

        #[unsafe(method(quit:))]
        fn quit(&self, _: &AnyObject) {
            HOTKEY.take();
            end_session(self.mtm());
            crate::pin::PinManager::close_all();
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }
    }
);

pub fn run() -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("AppKit 必须在主线程启动")?;
    autoreleasepool(|_| {
        let app = NSApplication::sharedApplication(mtm);
        if !app.setActivationPolicy(NSApplicationActivationPolicy::Accessory) {
            return Err("无法设置菜单栏应用模式".into());
        }
        let status =
            NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        status
            .button(mtm)
            .ok_or("无法创建菜单栏按钮")?
            .setTitle(ns_string!("RustSnap"));
        let menu = NSMenu::new(mtm);
        // SAFETY: Actions 无自定义字段，继承 NSObject.init。弱引用的 target 在 run 期间由局部变量持有。
        let actions: Retained<Actions> = unsafe { msg_send![Actions::alloc(mtm), init] };
        for (title, action) in [
            (ns_string!("截图"), sel!(capture:)),
            (ns_string!("退出"), sel!(quit:)),
        ] {
            // SAFETY: 两个选择子均对应 Actions 上接收一个菜单项的实例方法。
            unsafe {
                menu.addItemWithTitle_action_keyEquivalent(title, Some(action), ns_string!(""))
                    .setTarget(Some(&actions));
            }
        }
        status.setMenu(Some(&menu));
        HOTKEY.set(Some(HotKey::register(mtm)?));
        app.run();
        HOTKEY.take();
        end_session(mtm);
        crate::pin::PinManager::close_all();
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_sessions_block_duplicates_and_release_overlay() {
        let mut session = Session::<usize>::default();
        for i in 0..10 {
            let id = session.begin().unwrap();
            assert!(session.begin().is_none());
            assert!(session.pending(id));
            assert_eq!(session.complete(id, Ok(i)), Ok(Some(i)));
            assert!(!session.pending(id));
            assert!(session.begin().is_none());
            assert_eq!(session.reset(), Some(i));
        }
    }

    #[test]
    fn cancelled_capture_cannot_replace_next_session() {
        let mut session = Session::<()>::default();
        let old = session.begin().unwrap();
        assert!(session.reset().is_none());
        assert!(!session.pending(old));
        let new = session.begin().unwrap();
        assert!(!session.pending(old));
        assert_eq!(session.complete(old, Ok(())), Ok(None));
        assert!(session.pending(new));
    }

    #[test]
    fn failed_capture_allows_retry() {
        let mut session = Session::<()>::default();
        let id = session.begin().unwrap();
        assert!(session.complete(id, Err("failed".into())).is_err());
        assert!(session.begin().is_some());
    }
}
