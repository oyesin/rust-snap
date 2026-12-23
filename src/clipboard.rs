use objc2::{MainThreadMarker, rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardTypePNG};
use objc2_foundation::{NSArray, NSData};

use crate::export::Screenshot;

// 先在内存中准备好图像，失败时不触碰系统剪贴板。
pub fn png_item(shot: &Screenshot) -> Result<Retained<NSPasteboardItem>, String> {
    let item = NSPasteboardItem::new();
    // SAFETY: AppKit 的全局常量标识原生 PNG 数据。
    if !item.setData_forType(&NSData::with_bytes(&shot.png), unsafe {
        NSPasteboardTypePNG
    }) {
        return Err("无法准备剪贴板 PNG 数据".into());
    }
    Ok(item)
}

pub fn copy(_: MainThreadMarker, shot: &Screenshot) -> Result<(), String> {
    let item = png_item(shot)?;
    let items = NSArray::from_slice(&[ProtocolObject::from_ref(&*item)]);
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    if !board.writeObjects(&items) {
        return Err("系统剪贴板写入失败，请按 Enter 重试".into());
    }
    Ok(())
}
