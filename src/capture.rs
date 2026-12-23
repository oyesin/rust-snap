use std::{
    sync::mpsc::{self, Sender},
    time::Duration,
};

use block2::RcBlock;
use objc2::{AnyThread, rc::autoreleasepool};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
use objc2_core_graphics::{
    CGDisplayCopyDisplayMode, CGDisplayMode, CGImage, CGMainDisplayID,
    CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess,
};
use objc2_foundation::{NSArray, NSDictionary, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
    SCStreamErrorCode, SCStreamErrorDomain,
};

use crate::{Screenshot, check_dimensions};

const PERMISSION: &str = "缺少屏幕录制权限。请在「系统设置 → 隐私与安全性 → 屏幕与系统音频录制（屏幕录制）」中允许启动程序的终端或 IDE，重新打开它后再运行。";
type Outcome = Result<Screenshot, String>;

pub fn main_display() -> Outcome {
    if !objc2::available!(macos = 14.0) {
        return Err("需要 macOS 14 或更新版本".into());
    }
    if !CGPreflightScreenCaptureAccess() && !CGRequestScreenCaptureAccess() {
        return Err(PERMISSION.into());
    }

    let (tx, rx) = mpsc::channel();
    let callback = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            autoreleasepool(|_| {
                // SAFETY: ScreenCaptureKit 保证非空对象在本次回调期间有效。
                let result = unsafe { callback_value(content, error, "枚举显示器") }
                    .and_then(|content| request_image(content, tx.clone()));
                if let Err(err) = result {
                    let _ = tx.send(Err(err));
                }
            });
        },
    );
    // SAFETY: API 异步持有 block，闭包只捕获拥有所有权的线程安全发送端。
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&callback) };
    rx.recv_timeout(Duration::from_secs(30))
        .map_err(|err| format!("等待截图结果失败：{err}"))?
}

// 调用方保证两个指针均为空或在 'a 内有效，引用不能离开回调。
unsafe fn callback_value<'a, T>(
    value: *mut T,
    error: *mut NSError,
    stage: &str,
) -> Result<&'a T, String> {
    if let Some(error) = unsafe { error.as_ref() } {
        if error.code() == SCStreamErrorCode::UserDeclined.0
            && &*error.domain() == unsafe { SCStreamErrorDomain }
        {
            return Err(PERMISSION.into());
        }
        return Err(format!("{stage}失败：{error}"));
    }
    unsafe { value.as_ref() }.ok_or_else(|| format!("{stage}未返回结果"))
}

fn request_image(content: &SCShareableContent, tx: Sender<Outcome>) -> Result<(), String> {
    let id = CGMainDisplayID();
    // SAFETY: 只在枚举回调内读取系统返回的 SCDisplay 对象。
    let displays = unsafe { content.displays() };
    let display = displays
        .iter()
        .find(|d| unsafe { d.displayID() } == id)
        .ok_or_else(|| format!("可采集列表中找不到主显示器（ID {id}）"))?;
    // SCDisplay.width/height 以点计，当前显示模式的 pixelWidth/Height 以像素计。
    let mode = CGDisplayCopyDisplayMode(id).ok_or("无法读取主显示器模式")?;
    let width = CGDisplayMode::pixel_width(Some(&mode));
    let height = CGDisplayMode::pixel_height(Some(&mode));
    if width == 0 || height == 0 {
        return Err("主显示器像素尺寸无效".into());
    }

    let callback = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        autoreleasepool(|_| {
            // SAFETY: 在回调返回之前完成编码，跨线程只传递 Rust 数据。
            let result = unsafe { callback_value(image, error, "截图") }
                .and_then(|image| encode(image, (width, height)));
            let _ = tx.send(result);
        });
    });
    // SAFETY: 使用同一次枚举的显示器和空排除列表，配置仅在提交前修改。
    unsafe {
        let filter = SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &display,
            &NSArray::new(),
        );
        let config = SCStreamConfiguration::new();
        config.setWidth(width);
        config.setHeight(height);
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            &filter,
            &config,
            Some(&callback),
        );
    }
    Ok(())
}

fn encode(image: &CGImage, expected: (usize, usize)) -> Outcome {
    let width = CGImage::width(Some(image));
    let height = CGImage::height(Some(image));
    check_dimensions(expected, (width, height))?;
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), image);
    // SAFETY: 位图仅在当前线程使用，空字典采用 PNG 编码默认参数。
    let data = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .ok_or("PNG 编码失败")?;
    Ok(Screenshot {
        png: data.to_vec(),
        width,
        height,
    })
}
