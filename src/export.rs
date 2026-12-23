mod file;

use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};

use objc2::{AnyThread, MainThreadMarker, rc::Retained};
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSModalResponseCancel, NSModalResponseOK, NSSavePanel,
};
use objc2_core_graphics::CGImage;
use objc2_foundation::{
    NSArray, NSDate, NSDateFormatter, NSDictionary, NSLocale, NSPoint, NSRect, NSSize, NSString,
    ns_string,
};
use objc2_uniform_type_identifiers::UTTypePNG;

use crate::{check_dimensions, editor::annotation::Annotation, geometry::PixelRect, renderer};

pub struct Screenshot {
    pub png: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

pub fn conflict(path: &Path) -> String {
    format!("{} 已存在，请先移动或重命名该文件", path.display())
}

pub fn crop(
    image: &CGImage,
    pixels: PixelRect,
    annotations: &[Annotation],
) -> Result<Screenshot, String> {
    if pixels.width == 0
        || pixels.height == 0
        || pixels.width > CGImage::width(Some(image)).saturating_sub(pixels.x)
        || pixels.height > CGImage::height(Some(image)).saturating_sub(pixels.y)
    {
        return Err("选区为空或超出原图范围".into());
    }
    // CGImage 的裁剪原点已在左上角，不再做 AppKit 的 Y 轴转换。
    let rect = NSRect::new(
        NSPoint::new(pixels.x as f64, pixels.y as f64),
        NSSize::new(pixels.width as f64, pixels.height as f64),
    );
    let cropped = CGImage::with_image_in_rect(Some(image), rect).ok_or("裁剪选区失败")?;
    check_dimensions(
        (pixels.width, pixels.height),
        (
            CGImage::width(Some(&cropped)),
            CGImage::height(Some(&cropped)),
        ),
    )?;
    let rendered = renderer::composite(cropped, annotations)?;
    encode(&rendered)
}

pub fn encode(image: &CGImage) -> Result<Screenshot, String> {
    let width = CGImage::width(Some(image));
    let height = CGImage::height(Some(image));

    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), image);
    // SAFETY: 位图仅在当前线程使用，空字典采用 PNG 编码默认参数。
    let data = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .filter(|data| !data.is_empty())
    .ok_or("PNG 编码失败")?;
    Ok(Screenshot {
        png: data.to_vec(),
        width,
        height,
    })
}

pub fn save_no_clobber(shot: &Screenshot, path: &Path) -> Result<(), String> {
    let mut file = File::create_new(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::AlreadyExists {
            conflict(path)
        } else {
            format!("无法创建 {}：{err}", path.display())
        }
    })?;
    file.write_all(&shot.png)
        .map_err(|err| format!("写入 {} 失败，文件可能不完整：{err}", path.display()))?;
    report_saved(shot, path);
    Ok(())
}

fn report_saved(shot: &Screenshot, path: &Path) {
    println!(
        "{}（宽 {} 像素，高 {} 像素）",
        path.display(),
        shot.width,
        shot.height
    );
}

fn default_name() -> Retained<NSString> {
    let formatter = NSDateFormatter::new();
    formatter.setLocale(Some(&NSLocale::localeWithLocaleIdentifier(ns_string!(
        "en_US_POSIX"
    ))));
    formatter.setDateFormat(Some(ns_string!("'RustSnap-'yyyyMMdd-HHmmss'.png'")));
    formatter.stringFromDate(&NSDate::date())
}

fn choose_path(mtm: MainThreadMarker) -> Result<Option<PathBuf>, String> {
    let panel = NSSavePanel::savePanel(mtm);
    // SAFETY: macOS 14+ 提供全局不可变的 PNG 类型。
    panel.setAllowedContentTypes(&NSArray::from_slice(&[unsafe { UTTypePNG }]));
    panel.setAllowsOtherFileTypes(false);
    panel.setCanCreateDirectories(true);
    panel.setExtensionHidden(false);
    panel.setNameFieldStringValue(&default_name());
    let response = panel.runModal();
    if response == NSModalResponseCancel {
        return Ok(None);
    }
    if response != NSModalResponseOK {
        return Err("无法显示保存对话框".into());
    }
    let path = panel
        .URL()
        .and_then(|url| url.to_file_path())
        .ok_or("无法读取保存位置")?;
    Ok(Some(path))
}

#[derive(Debug, PartialEq, Eq)]
pub enum SaveResult {
    Cancelled,
    Saved,
}

pub fn save_from_panel(mtm: MainThreadMarker, shot: &Screenshot) -> Result<SaveResult, String> {
    // NSSavePanel 已完成同名确认。路径不离开本次调用，重试必须重新选取。
    save_selected(choose_path(mtm)?.as_deref(), shot)
}

pub fn save_selected(path: Option<&Path>, shot: &Screenshot) -> Result<SaveResult, String> {
    let result =
        file::save(path, |file| file.write_all(&shot.png)).map_err(|err| err.to_string())?;
    if let Some(path) = path {
        report_saved(shot, path);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_png_name_has_a_local_timestamp() {
        objc2::rc::autoreleasepool(|_| {
            let name = default_name().to_string();
            let stamp = name
                .strip_prefix("RustSnap-")
                .unwrap()
                .strip_suffix(".png")
                .unwrap();
            let (date, time) = stamp.split_once('-').unwrap();
            assert_eq!((date.len(), time.len()), (8, 6));
            assert!(date.bytes().chain(time.bytes()).all(|b| b.is_ascii_digit()));
        });
    }
}
