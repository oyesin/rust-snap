//! 编辑框与离屏绘制都使用 TextKit 1，坐标和字号均为原图像素。
use objc2::{AnyThread, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSColor, NSFont, NSFontAttributeName, NSForegroundColorAttributeName, NSGraphicsContext,
    NSLayoutManager, NSTextContainer, NSTextStorage,
};
use objc2_core_graphics::CGContext;
use objc2_foundation::{NSAttributedString, NSDictionary, NSPoint, NSSize, NSString, ns_string};

use crate::{
    editor::annotation::{Color, FontSize},
    geometry::Point,
};

// 保留显式换行，长行由编辑框滚动显示，最终由选区裁切。
pub const DOCUMENT_SIZE: NSSize = NSSize::new(10_000_000., 10_000_000.);

pub fn configure(container: &NSTextContainer) {
    container.setWidthTracksTextView(false);
    container.setHeightTracksTextView(false);
    container.setSize(DOCUMENT_SIZE);
    container.setLineFragmentPadding(0.);
}

pub fn font(size: FontSize) -> Retained<NSFont> {
    // 优先使用苹方简体；缺失时用系统字体，其余缺字交由 TextKit 的系统字体级联处理。
    NSFont::fontWithName_size(ns_string!("PingFangSC-Regular"), size.pixels())
        .unwrap_or_else(|| NSFont::systemFontOfSize(size.pixels()))
}

pub fn ink(color: Color) -> Retained<NSColor> {
    let (r, g, b) = color.rgb();
    NSColor::colorWithDeviceRed_green_blue_alpha(r, g, b, 1.)
}

pub fn draw(cg: &CGContext, position: Point, content: &str, size: FontSize, color: Color) {
    let attrs = NSDictionary::<NSString, AnyObject>::from_slices(
        // SAFETY: 两个 AppKit 属性分别对应 NSFont 和 NSColor。
        &unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] },
        &[&*font(size), &*ink(color)],
    );
    let string = unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(content),
            Some(&attrs),
        )
    };
    let storage = NSTextStorage::new();
    storage.setAttributedString(&string);
    let layout = NSLayoutManager::new();
    layout.setBackgroundLayoutEnabled(false);
    let container = NSTextContainer::initWithSize(NSTextContainer::alloc(), DOCUMENT_SIZE);
    configure(&container);
    layout.addTextContainer(&container);
    storage.addLayoutManager(&layout);
    // 直接绘制排版得到的字形范围，不按字符宽度估算换行或基线。
    let glyphs = layout.glyphRangeForTextContainer(&container);
    let previous = NSGraphicsContext::currentContext();
    let context = NSGraphicsContext::graphicsContextWithCGContext_flipped(cg, true);
    CGContext::save_g_state(Some(cg));
    NSGraphicsContext::setCurrentContext(Some(&context));
    layout.drawGlyphsForGlyphRange_atPoint(glyphs, NSPoint::new(position.x, position.y));
    NSGraphicsContext::setCurrentContext(previous.as_deref());
    CGContext::restore_g_state(Some(cg));
}
