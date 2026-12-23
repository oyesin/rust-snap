use crate::geometry::Point;

/// 选区内的图像像素坐标，以选区左上角为原点，Y 向下。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Annotation {
    Arrow { start: Point, end: Point },
}
