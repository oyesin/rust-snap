use crate::hotkey::Shortcut;
use objc2::{AnyThread, Message, rc::Retained};
use objc2_foundation::{NSBundle, NSString, NSUserDefaults, ns_string};

pub struct Preferences {
    defaults: Retained<NSUserDefaults>,
    domain: Retained<NSString>,
}

impl Preferences {
    pub fn open() -> Result<Self, &'static str> {
        Self::for_domain(ns_string!("com.rustsnap.RustSnap"))
    }

    fn for_domain(domain: &NSString) -> Result<Self, &'static str> {
        // macOS 拒绝将当前应用的 bundle ID 用作额外的 suite。
        let defaults = if NSBundle::mainBundle().bundleIdentifier().as_deref() == Some(domain) {
            NSUserDefaults::standardUserDefaults()
        } else {
            NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(domain))
                .ok_or("无法打开 RustSnap 的系统偏好设置。")?
        };
        Ok(Self {
            defaults,
            domain: domain.retain(),
        })
    }

    pub fn load(&self) -> Result<Option<Shortcut>, &'static str> {
        // 只读取应用自己的持久域，排除全局偏好及命令行参数。
        let value = self
            .defaults
            .persistentDomainForName(&self.domain)
            .and_then(|domain| domain.objectForKey(ns_string!("ScreenshotShortcut")));
        let Some(value) = value else { return Ok(None) };
        const INVALID: &str = "保存的截图快捷键无效，请在设置中重新选择。";
        let value = value
            .downcast::<NSString>()
            .map_err(|_| INVALID)?
            .to_string();
        let (code, modifiers) = value.split_once(':').ok_or(INVALID)?;
        Shortcut::new(
            code.parse().map_err(|_| INVALID)?,
            modifiers.parse().map_err(|_| INVALID)?,
        )
        .map(Some)
        .map_err(|_| INVALID)
    }

    pub fn save(&self, shortcut: Shortcut) {
        let (code, modifiers) = shortcut.parts();
        let value = NSString::from_str(&format!("{code}:{modifiers}"));
        // SAFETY: NSString 是 UserDefaults 支持的属性列表值。
        unsafe {
            self.defaults
                .setObject_forKey(Some(&value), ns_string!("ScreenshotShortcut"))
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_app_kit::NSEventModifierFlags;

    #[test]
    fn shortcut_round_trips_and_corrupt_values_are_reported() {
        let name = NSString::from_str(&format!("com.rustsnap.test.{}", std::process::id()));
        let prefs = Preferences::for_domain(&name).unwrap();
        prefs.defaults.removePersistentDomainForName(&name);
        assert_eq!(prefs.load(), Ok(None));
        let shortcut = Shortcut::from_event(0, NSEventModifierFlags::Option).unwrap();
        prefs.save(shortcut);
        assert_eq!(
            Preferences::for_domain(&name).unwrap().load(),
            Ok(Some(shortcut))
        );
        for corrupt in ["invalid", "999:2048", "0:0", "0:65535", "13:256"] {
            // SAFETY: 合法的 plist 字符串，内容有意损坏。
            unsafe {
                prefs.defaults.setObject_forKey(
                    Some(&NSString::from_str(corrupt)),
                    ns_string!("ScreenshotShortcut"),
                );
            }
            assert!(prefs.load().is_err());
        }
        prefs.defaults.removePersistentDomainForName(&name);
    }
}
