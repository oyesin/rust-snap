//! 逻辑坐标和图像像素均以左上角为原点，向右、向下为正。

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn clamped(self, bounds: Size) -> Self {
        Self::new(
            self.x.clamp(0., bounds.width),
            self.y.clamp(0., bounds.height),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Rect {
    pub fn between(a: Point, b: Point) -> Self {
        Self {
            left: a.x.min(b.x),
            top: a.y.min(b.y),
            right: a.x.max(b.x),
            bottom: a.y.max(b.y),
        }
    }

    pub fn has_area(self) -> bool {
        self.left < self.right && self.top < self.bottom
    }

    pub fn contains(self, point: Point) -> bool {
        (self.left..=self.right).contains(&point.x) && (self.top..=self.bottom).contains(&point.y)
    }

    pub fn pixels(self, overlay: Size, image: (usize, usize)) -> Option<PixelRect> {
        // 先排除零面积，避免非整数位置的单击因向外取整而变成一个像素。
        if !self.has_area() {
            return None;
        }
        let (x, width) = pixel_span(self.left, self.right, overlay.width, image.0)?;
        let (y, height) = pixel_span(self.top, self.bottom, overlay.height, image.1)?;
        Some(PixelRect {
            x,
            y,
            width,
            height,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl PixelRect {
    pub fn translated(self, (dx, dy): (isize, isize), image: (usize, usize)) -> Self {
        Self {
            x: self.x.saturating_add_signed(dx).min(image.0 - self.width),
            y: self.y.saturating_add_signed(dy).min(image.1 - self.height),
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PixelMapping {
    pub overlay: Size,
    pub image: (usize, usize),
}

impl PixelMapping {
    // 预览和命中测试只读取像素边界，不能把预览再向外取整写回选区。
    pub fn logical_rect(self, r: PixelRect) -> Rect {
        let x = |px: usize| px as f64 * self.overlay.width / self.image.0 as f64;
        let y = |px: usize| px as f64 * self.overlay.height / self.image.1 as f64;
        Rect {
            left: x(r.x),
            top: y(r.y),
            right: x(r.x + r.width),
            bottom: y(r.y + r.height),
        }
    }

    // 仅用于标注输入。保留亚像素位置，拖出选区时将端点限制在图像边界。
    pub fn local_pixel(self, point: Point, r: PixelRect) -> Point {
        Point::new(
            point.x * self.image.0 as f64 / self.overlay.width - r.x as f64,
            point.y * self.image.1 as f64 / self.overlay.height - r.y as f64,
        )
        .clamped(Size {
            width: r.width as f64,
            height: r.height as f64,
        })
    }

    pub fn pixel_delta(self, anchor: Point, point: Point) -> (isize, isize) {
        let dx = (point.x - anchor.x) * self.image.0 as f64 / self.overlay.width;
        let dy = (point.y - anchor.y) * self.image.1 as f64 / self.overlay.height;
        (dx.round() as isize, dy.round() as isize)
    }
}

fn pixel_span(min: f64, max: f64, logical: f64, pixels: usize) -> Option<(usize, usize)> {
    if !logical.is_finite() || logical <= 0. || !min.is_finite() || !max.is_finite() {
        return None;
    }
    // 每个轴独立按 pixels / logical 换算。先乘再除，减少整数边界上的舍入误差。
    let scale = |edge: f64| edge * pixels as f64 / logical;
    let start = scale(min).floor().clamp(0., pixels as f64) as usize;
    let end = scale(max).ceil().clamp(0., pixels as f64) as usize;
    (end > start).then(|| (start, end - start))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Size = Size {
        width: 100.,
        height: 80.,
    };

    #[test]
    fn converts_each_edge_at_native_and_retina_scales() {
        let r = Rect::between(Point::new(1.75, 4.25), Point::new(10.25, 12.75));
        assert_eq!(
            r.pixels(SIZE, (100, 80)),
            Some(PixelRect {
                x: 1,
                y: 4,
                width: 10,
                height: 9
            })
        );
        assert_eq!(
            r.pixels(SIZE, (200, 160)),
            Some(PixelRect {
                x: 3,
                y: 8,
                width: 18,
                height: 18
            })
        );
    }

    #[test]
    fn scales_axes_independently_and_preserves_exact_edges() {
        let r = Rect::between(Point::new(3., 5.), Point::new(11., 15.));
        assert_eq!(
            r.pixels(SIZE, (150, 100)),
            Some(PixelRect {
                x: 4,
                y: 6,
                width: 13,
                height: 13
            })
        );
        let r = Rect::between(Point::new(0., 0.), Point::new(50., 40.));
        assert_eq!(r.pixels(SIZE, (110, 120)).unwrap().width, 55);
    }

    #[test]
    fn clips_to_image_and_rejects_outside_or_empty_rectangles() {
        let r = Rect::between(Point::new(-5., -4.), Point::new(101., 90.));
        assert_eq!(
            r.pixels(SIZE, (200, 160)),
            Some(PixelRect {
                x: 0,
                y: 0,
                width: 200,
                height: 160
            })
        );
        assert_eq!(r.pixels(SIZE, (0, 160)), None);
        assert_eq!(r.pixels(Size { height: 0., ..SIZE }, (200, 160)), None);
        for (a, b) in [
            ((0.1, 2.), (0.1, 3.)),
            ((1., 2.2), (2., 2.2)),
            ((-5., 1.), (-1., 5.)),
            ((10., 80.), (20., 95.)),
        ] {
            let r = Rect::between(Point::new(a.0, a.1), Point::new(b.0, b.1));
            assert_eq!(r.pixels(SIZE, (200, 160)), None);
        }
    }
}
