use objc2::MainThreadMarker;
use objc2_app_kit::NSEventModifierFlags as Flags;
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
const SIGNATURE: u32 = u32::from_be_bytes(*b"RSnp");
const HOT_KEY_EXISTS: i32 = -9878; // eventHotKeyExistsErr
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
    if status != 0 || id.signature != SIGNATURE {
        return -9874; // eventNotHandledErr
    }
    if let Some(mtm) = MainThreadMarker::new() {
        crate::app::hotkey_pressed(mtm, id.id);
    }
    0
}

const COMMAND: u32 = 1 << 8;
const SHIFT: u32 = 1 << 9;
const OPTION: u32 = 1 << 11;
const CONTROL: u32 = 1 << 12;
const MODIFIERS: [(Flags, u32, &str); 4] = [
    (Flags::Control, CONTROL, "Control"),
    (Flags::Option, OPTION, "Option"),
    (Flags::Shift, SHIFT, "Shift"),
    (Flags::Command, COMMAND, "Command"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortcut {
    code: u16,
    modifiers: u32,
    name: &'static str,
}

impl Shortcut {
    pub const DEFAULT: Self = Self {
        code: 0x07,
        modifiers: CONTROL | SHIFT,
        name: "X",
    };

    pub fn from_event(code: u16, flags: Flags) -> Result<Self, &'static str> {
        let mut modifiers = 0;
        for (flag, bit, _) in MODIFIERS {
            if flags.contains(flag) {
                modifiers |= bit;
            }
        }
        Self::new(code, modifiers)
    }

    pub(crate) fn new(code: u16, modifiers: u32) -> Result<Self, &'static str> {
        if modifiers & !(COMMAND | SHIFT | OPTION | CONTROL) != 0 {
            return Err("快捷键包含不支持的修饰键。");
        }
        if modifiers & (COMMAND | CONTROL | OPTION) == 0 {
            return Err("请同时按住 Control、Option 或 Command。");
        }
        if (modifiers & COMMAND != 0
            && (modifiers & (CONTROL | OPTION) == 0 || matches!(code, 0x0c | 0x0d)))
            || code == 0x35
        {
            return Err("此组合键为应用保留，请选择其他快捷键。");
        }
        let name = key_name(code).ok_or("此按键无法用作截图快捷键。")?;
        Ok(Self {
            code,
            modifiers,
            name,
        })
    }

    pub(crate) fn parts(self) -> (u16, u32) {
        (self.code, self.modifiers)
    }

    pub fn label(self) -> String {
        let mut keys = Vec::new();
        for (_, bit, name) in MODIFIERS {
            if self.modifiers & bit != 0 {
                keys.push(name);
            }
        }
        keys.push(self.name);
        keys.join(" + ")
    }
}

fn key_name(code: u16) -> Option<&'static str> {
    // Carbon 虚拟键码表示物理键位。印刷字符使用 macOS 的 ANSI 键位名称。
    const ANSI: [&str; 52] = [
        "A", "S", "D", "F", "H", "G", "Z", "X", "C", "V", "§", "B", "Q", "W", "E", "R", "Y", "T",
        "1", "2", "3", "4", "6", "5", "=", "9", "7", "-", "8", "0", "]", "O", "U", "[", "I", "P",
        "Return", "L", "J", "'", "K", ";", "\\", ",", "/", "N", "M", ".", "Tab", "Space", "`",
        "Delete",
    ];
    Some(match code {
        0..=0x33 => ANSI[usize::from(code)],
        0x4c => "Keypad Enter",
        0x73 => "Home",
        0x74 => "Page Up",
        0x75 => "Forward Delete",
        0x77 => "End",
        0x79 => "Page Down",
        0x7b => "Left Arrow",
        0x7c => "Right Arrow",
        0x7d => "Down Arrow",
        0x7e => "Up Arrow",
        0x7a => "F1",
        0x78 => "F2",
        0x63 => "F3",
        0x76 => "F4",
        0x60 => "F5",
        0x61 => "F6",
        0x62 => "F7",
        0x64 => "F8",
        0x65 => "F9",
        0x6d => "F10",
        0x67 => "F11",
        0x6f => "F12",
        _ => return None,
    })
}

struct Registration {
    shortcut: Shortcut,
    id: u32,
    key: Handle,
}

impl Registration {
    fn new(target: Handle, shortcut: Shortcut, id: u32) -> Result<Self, String> {
        let mut key = null_mut();
        // SAFETY: target 是主线程的应用事件目标，Carbon 通过 key 返回独占注册句柄。
        let status = unsafe {
            RegisterEventHotKey(
                u32::from(shortcut.code),
                shortcut.modifiers,
                HotKeyId {
                    signature: SIGNATURE,
                    id,
                },
                target,
                1,
                &mut key, // kEventHotKeyExclusive
            )
        };
        if status == HOT_KEY_EXISTS {
            return Err(format!("无法注册 {}，该组合键已被占用。", shortcut.label()));
        }
        if status != 0 {
            return Err(format!(
                "macOS 无法注册 {}（OSStatus {status}）。请选择其他组合键。",
                shortcut.label()
            ));
        }
        Ok(Self { shortcut, id, key })
    }

    fn unregister(&mut self) -> Result<(), i32> {
        if !self.key.is_null() {
            // SAFETY: 此注册独占有效句柄，成功后立即清空。
            let status = unsafe { UnregisterEventHotKey(self.key) };
            if status != 0 {
                return Err(status);
            }
            self.key = null_mut();
        }
        Ok(())
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let _ = self.unregister();
    }
}

pub struct HotKey {
    handler: Handle,
    target: Handle,
    active: Option<Registration>,
    next_id: u32,
}

impl HotKey {
    pub fn install(_: MainThreadMarker) -> Result<Self, String> {
        let mut handler = null_mut();
        // SAFETY: 在主线程安装 Carbon 事件处理器，回调不借用数据。
        let target = unsafe { GetApplicationEventTarget() };
        let status =
            unsafe { InstallEventHandler(target, pressed, 1, &PRESSED, null_mut(), &mut handler) };
        if status != 0 {
            return Err(format!("安装快捷键事件处理器失败（OSStatus {status}）。"));
        }
        Ok(Self {
            handler,
            target,
            active: None,
            next_id: 0,
        })
    }

    pub fn active(&self) -> Option<Shortcut> {
        self.active
            .as_ref()
            .map(|registration| registration.shortcut)
    }

    pub fn matching(&self, id: u32) -> Option<Shortcut> {
        self.active
            .as_ref()
            .filter(|registration| registration.id == id)
            .map(|registration| registration.shortcut)
    }

    pub fn update(&mut self, shortcut: Shortcut) -> Result<(), String> {
        if self.active() == Some(shortcut) {
            return Ok(());
        }
        // 每次尝试使用独立 ID，以忽略旧注册已经排队的事件。
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or("快捷键注册次数已达上限，请重新启动 RustSnap。")?;
        let replacement = Registration::new(self.target, shortcut, self.next_id)?;
        if let Some(old) = &mut self.active {
            old.unregister().map_err(|status| {
                format!(
                    "无法替换当前快捷键 {}（OSStatus {status}）。",
                    old.shortcut.label()
                )
            })?;
        }
        self.active = Some(replacement);
        Ok(())
    }
}

impl Drop for HotKey {
    fn drop(&mut self) {
        self.active.take();
        // SAFETY: install 返回的处理器句柄由 HotKey 独占。
        unsafe { RemoveEventHandler(self.handler) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_shortcuts_use_carbon_modifiers_and_show_the_full_combination() {
        let shortcut = Shortcut::from_event(0, Flags::Option | Flags::CapsLock).unwrap();
        assert_eq!(shortcut.parts(), (0, OPTION));
        assert_eq!(shortcut.label(), "Option + A");
        assert_eq!(
            Shortcut::from_event(0x07, Flags::Control | Flags::Shift),
            Ok(Shortcut::DEFAULT),
        );
        assert_eq!(Shortcut::DEFAULT.label(), "Control + Shift + X");
    }

    #[test]
    fn rejects_unmodified_letters_and_reserved_application_shortcuts() {
        for (code, flags) in [
            (0, Flags::empty()),
            (0, Flags::Shift),
            (0x0d, Flags::Command),                // Close
            (0x0c, Flags::Command),                // Quit
            (0x01, Flags::Command),                // Save
            (0x06, Flags::Command | Flags::Shift), // Redo
            (0x24, Flags::Command),                // Confirm annotation
            (0x35, Flags::Control),                // Cancel capture
        ] {
            assert!(Shortcut::from_event(code, flags).is_err());
        }
    }
}
