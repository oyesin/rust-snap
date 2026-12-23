use objc2::MainThreadMarker;
use std::{ffi::c_void, ptr::null_mut};

// HIToolbox/CarbonEvents{,Core}.h。ItemCount 和 ByteCount 为 unsigned long。
type Handle = *mut c_void;
#[repr(C)]
struct EventType {
    class: u32,
    kind: u32,
}
#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct HotKeyId {
    signature: u32,
    id: u32,
}
const ID: HotKeyId = HotKeyId {
    signature: u32::from_be_bytes(*b"RSnp"),
    id: 1,
};
const PRESSED: EventType = EventType {
    class: u32::from_be_bytes(*b"keyb"),
    kind: 5,
};

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> Handle;
    fn InstallEventHandler(
        target: Handle,
        handler: extern "C" fn(Handle, Handle, Handle) -> i32,
        count: usize,
        types: *const EventType,
        data: Handle,
        out: *mut Handle,
    ) -> i32;
    fn RemoveEventHandler(handler: Handle) -> i32;
    fn RegisterEventHotKey(
        key: u32,
        modifiers: u32,
        id: HotKeyId,
        target: Handle,
        options: u32,
        out: *mut Handle,
    ) -> i32;
    fn UnregisterEventHotKey(key: Handle) -> i32;
    fn GetEventParameter(
        event: Handle,
        name: u32,
        kind: u32,
        actual: *mut u32,
        size: usize,
        used: *mut usize,
        data: Handle,
    ) -> i32;
}

extern "C" fn pressed(_: Handle, event: Handle, _: Handle) -> i32 {
    let mut id = HotKeyId {
        signature: 0,
        id: 0,
    };
    // SAFETY: Carbon 在处理期间持有 event，直接参数为 EventHotKeyID。
    let status = unsafe {
        GetEventParameter(
            event,
            u32::from_be_bytes(*b"----"),
            u32::from_be_bytes(*b"hkid"),
            null_mut(),
            size_of::<HotKeyId>(),
            null_mut(),
            (&raw mut id).cast(),
        )
    };
    if status != 0 || id != ID {
        return -9874;
    } // eventNotHandledErr
    if let Some(mtm) = MainThreadMarker::new() {
        crate::app::start(mtm);
    }
    0
}

pub struct HotKey {
    key: Handle,
    handler: Handle,
}

impl HotKey {
    pub fn register(_: MainThreadMarker) -> Result<Self, String> {
        let mut handler = null_mut();
        let mut key = null_mut();
        // SAFETY: 只在主线程安装，回调无借用数据，注册失败则撤销已装的处理器。
        unsafe {
            let target = GetApplicationEventTarget();
            let status =
                InstallEventHandler(target, pressed, 1, &PRESSED, null_mut(), &mut handler);
            if status != 0 {
                return Err(format!("安装快捷键事件处理器失败（OSStatus {status}）"));
            }
            // kVK_ANSI_X, controlKey | shiftKey, kEventHotKeyExclusive
            let status = RegisterEventHotKey(0x07, (1 << 12) | (1 << 9), ID, target, 1, &mut key);
            if status != 0 {
                RemoveEventHandler(handler);
                return Err(format!(
                    "无法注册 Control + Shift + X，可能已被占用（OSStatus {status}）"
                ));
            }
        }
        Ok(Self { key, handler })
    }
}

impl Drop for HotKey {
    fn drop(&mut self) {
        // SAFETY: 两个句柄均由 register 独占，且不能跨线程移动。
        unsafe {
            UnregisterEventHotKey(self.key);
            RemoveEventHandler(self.handler);
        }
    }
}
