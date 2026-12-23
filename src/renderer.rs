//! 预览和导出使用相同的像素路径。只有绘制目标的原点和缩放不同。
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGContext, CGImage, CGImageAlphaInfo,
    CGInterpolationQuality, CGLineCap, CGLineJoin,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::{
    capture::Frame,
    editor::annotation::{Annotation, StrokeStyle},
    geometry::{Point, Rect},
};

pub fn composite(cropped: Frame, annotations: &[Annotation]) -> Result<Frame, String> {
    if annotations.is_empty() {
        return Ok(cropped);
    }
    let width = CGImage::width(Some(&cropped));
    let height = CGImage::height(Some(&cropped));
    let space = CGImage::color_space(Some(&cropped)).ok_or("无法读取原图色彩空间")?;
    // SAFETY: 空指针和零行宽让 Core Graphics 分配并管理缓冲区，保留截图的 RGB 色彩空间。
    let cg = unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            width,
            height,
            8,
            0,
            Some(&space),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }
    .ok_or("无法创建标注位图")?;
    let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(width as f64, height as f64));
    CGContext::set_interpolation_quality(Some(&cg), CGInterpolationQuality::None);
    CGContext::draw_image(Some(&cg), bounds, Some(&cropped));
    draw(&cg, bounds, (width, height), annotations.iter());
    CGBitmapContextCreateImage(Some(&cg)).ok_or_else(|| "无法合成标注".into())
}

pub fn draw<'a>(
    cg: &CGContext,
    target: NSRect,
    (width, height): (usize, usize),
    annotations: impl Iterator<Item = &'a Annotation>,
) {
    // 两种 CGContext 均为左下原点。把局部像素空间映射到目标矩形，不修改标注本身。
    CGContext::save_g_state(Some(cg));
    CGContext::clip_to_rect(Some(cg), target);
    CGContext::translate_ctm(
        Some(cg),
        target.origin.x,
        target.origin.y + target.size.height,
    );
    CGContext::scale_ctm(
        Some(cg),
        target.size.width / width as f64,
        -target.size.height / height as f64,
    );
    for annotation in annotations {
        match *annotation {
            Annotation::Arrow { start, end, style } => {
                let (r, g, b) = style.color.rgb();
                CGContext::set_rgb_fill_color(Some(cg), r, g, b, 1.);
                draw_arrow(cg, start, end, style.width.pixels());
            }
            Annotation::Rectangle { bounds, style } => {
                stroke(cg, style);
                CGContext::stroke_rect(Some(cg), pixel_rect(bounds))
            }
            Annotation::Ellipse { bounds, style } => {
                stroke(cg, style);
                CGContext::stroke_ellipse_in_rect(Some(cg), pixel_rect(bounds))
            }
            Annotation::Freehand { ref points, style } => draw_freehand(cg, points, style),
            Annotation::Text {
                position,
                ref content,
                font_size,
                color,
            } => crate::text::draw(cg, position, content, font_size, color),
        }
    }
    CGContext::restore_g_state(Some(cg));
}

fn stroke(cg: &CGContext, style: StrokeStyle) {
    let (r, g, b) = style.color.rgb();
    CGContext::set_rgb_stroke_color(Some(cg), r, g, b, 1.);
    CGContext::set_line_width(Some(cg), style.width.pixels());
}

fn draw_freehand(cg: &CGContext, points: &[Point], style: StrokeStyle) {
    let Some((start, rest)) = points.split_first() else {
        return;
    };
    CGContext::save_g_state(Some(cg));
    stroke(cg, style);
    let cg = Some(cg);
    CGContext::set_line_cap(cg, CGLineCap::Round);
    CGContext::set_line_join(cg, CGLineJoin::Round);
    CGContext::begin_path(cg);
    CGContext::move_to_point(cg, start.x, start.y);
    // 一条连续路径连接稀疏采样点，零长度线段的圆头也能画出单击的圆点。
    if rest.is_empty() {
        CGContext::add_line_to_point(cg, start.x, start.y);
    }
    for p in rest {
        CGContext::add_line_to_point(cg, p.x, p.y);
    }
    CGContext::stroke_path(cg);
    CGContext::restore_g_state(cg);
}

fn pixel_rect(bounds: Rect) -> NSRect {
    NSRect::new(
        NSPoint::new(bounds.left, bounds.top),
        NSSize::new(bounds.right - bounds.left, bounds.bottom - bounds.top),
    )
}

fn draw_arrow(cg: &CGContext, start: Point, end: Point, width: f64) {
    let (dx, dy) = (end.x - start.x, end.y - start.y);
    let length = dx.hypot(dy);
    if length == 0. {
        return;
    }
    let (ux, uy) = (dx / length, dy / length);
    // 中档保留原有 18 像素箭头和 5 像素箭杆。
    let head = (8. + 2. * width).min(length * 0.55);
    let wing = head * 0.48;
    let shaft = (width / 2.).min(wing * 0.4);
    // 沿箭头轴和垂线构造一个实心轮廓，尖端正好在 end，短箭头按比例收窄。
    let cg = Some(cg);
    let line = |back: f64, side: f64| {
        CGContext::add_line_to_point(
            cg,
            end.x - ux * back - uy * side,
            end.y - uy * back + ux * side,
        );
    };
    CGContext::begin_path(cg);
    CGContext::move_to_point(cg, end.x, end.y);
    line(head, wing);
    line(head, shaft);
    line(length, shaft);
    line(length, -shaft);
    line(head, -shaft);
    line(head, -wing);
    CGContext::close_path(cg);
    CGContext::fill_path(cg);
}
