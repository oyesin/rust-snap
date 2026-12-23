//! 预览和导出共享标注绘制与像素合成。
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGBitmapContextGetBytesPerRow,
    CGBitmapContextGetData, CGBlendMode, CGContext, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, CGInterpolationQuality, CGLineCap, CGLineJoin,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::{
    capture::Frame,
    display::check_dimensions,
    editor::annotation::{Annotation, Redaction, StrokeStyle},
    geometry::{PixelRect, Point, Rect},
};

pub fn crop_image(image: &CGImage, pixels: PixelRect) -> Result<Frame, String> {
    if pixels.width == 0
        || pixels.height == 0
        || pixels.width > CGImage::width(Some(image)).saturating_sub(pixels.x)
        || pixels.height > CGImage::height(Some(image)).saturating_sub(pixels.y)
    {
        return Err("选区为空或超出原图范围".into());
    }
    // CGImage 的裁剪原点在左上角。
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
    Ok(cropped)
}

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
            CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::Order32Big.0,
        )
    }
    .ok_or("无法创建标注位图")?;
    let bounds = NSRect::new(NSPoint::ZERO, NSSize::new(width as f64, height as f64));
    CGContext::set_interpolation_quality(Some(&cg), CGInterpolationQuality::None);
    replace_image(&cg, bounds, &cropped);
    // 遇到遮盖时，先绘制它之前的标注，再对当前位图取样或覆盖。
    let mut start = 0;
    for (index, annotation) in annotations.iter().enumerate() {
        if let Annotation::Redaction {
            bounds: area,
            effect,
        } = *annotation
        {
            draw(
                &cg,
                bounds,
                (width, height),
                annotations[start..index].iter(),
            );
            redact(&cg, (width, height), area, effect)?;
            start = index + 1;
        }
    }
    draw(&cg, bounds, (width, height), annotations[start..].iter());
    CGBitmapContextCreateImage(Some(&cg)).ok_or_else(|| "无法合成标注".into())
}

pub fn replace_image(cg: &CGContext, target: NSRect, image: &CGImage) {
    let cg = Some(cg);
    CGContext::save_g_state(cg);
    // 替换包括 alpha 在内的像素，避免半透明马赛克与原图再次混合。
    CGContext::set_blend_mode(cg, CGBlendMode::Copy);
    CGContext::draw_image(cg, target, Some(image));
    CGContext::restore_g_state(cg);
}

fn redact(
    cg: &CGContext,
    (width, height): (usize, usize),
    area: PixelRect,
    effect: Redaction,
) -> Result<(), String> {
    CGContext::flush(Some(cg));
    let stride = CGBitmapContextGetBytesPerRow(Some(cg));
    let data = CGBitmapContextGetData(Some(cg)).cast::<u8>();
    if data.is_null() {
        return Err("无法读取标注位图像素".into());
    }
    // SAFETY: composite 独占这张 RGBA 位图。所有 CG 绘制已提交，借用期间不调用 CGContext。
    let rgba = unsafe { std::slice::from_raw_parts_mut(data, stride * height) };
    let right = area.x.saturating_add(area.width).min(width);
    let bottom = area.y.saturating_add(area.height).min(height);
    if area.x >= right || area.y >= bottom {
        return Ok(());
    }
    match effect {
        Redaction::Blackout => {
            for y in area.y..bottom {
                let row = &mut rgba[y * stride + area.x * 4..y * stride + right * 4];
                row.as_chunks_mut::<4>().0.fill([0, 0, 0, 255]);
            }
        }
        Redaction::Mosaic(size) => {
            let step = size.pixels();
            for top in (area.y..bottom).step_by(step) {
                let end_y = (top + step).min(bottom);
                for left in (area.x..right).step_by(step) {
                    let end_x = (left + step).min(right);
                    let mut sum = [0u32; 4];
                    for y in top..end_y {
                        let row = &rgba[y * stride + left * 4..y * stride + end_x * 4];
                        for pixel in row.as_chunks::<4>().0 {
                            for (total, &channel) in sum.iter_mut().zip(pixel) {
                                *total += u32::from(channel);
                            }
                        }
                    }
                    let count = ((end_x - left) * (end_y - top)) as u32;
                    let average = sum.map(|channel| ((channel + count / 2) / count) as u8);
                    for y in top..end_y {
                        let row = &mut rgba[y * stride + left * 4..y * stride + end_x * 4];
                        row.as_chunks_mut::<4>().0.fill(average);
                    }
                }
            }
        }
    }
    Ok(())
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
            Annotation::Redaction { .. } => unreachable!("遮盖必须在像素位图中合成"),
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
