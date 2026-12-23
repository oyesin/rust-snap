use crate::geometry::{PixelRect, Point, Rect};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Color {
    #[default]
    Red,
    Yellow,
    Green,
    Blue,
    White,
    Black,
}

impl Color {
    pub fn rgb(self) -> (f64, f64, f64) {
        match self {
            Self::Red => (1., 0., 0.),
            Self::Yellow => (1., 1., 0.),
            Self::Green => (0., 1., 0.),
            Self::Blue => (0., 0., 1.),
            Self::White => (1., 1., 1.),
            Self::Black => (0., 0., 0.),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineWidth {
    Thin,
    #[default]
    Medium,
    Thick,
}

impl LineWidth {
    pub fn pixels(self) -> f64 {
        match self {
            Self::Thin => 2.,
            Self::Medium => 5.,
            Self::Thick => 8.,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StrokeStyle {
    pub color: Color,
    pub width: LineWidth,
}

/// 选区内的图像像素坐标，以选区左上角为原点，Y 向下。
#[derive(Clone, Debug, PartialEq)]
pub enum Annotation {
    Arrow {
        start: Point,
        end: Point,
        style: StrokeStyle,
    },
    Rectangle {
        bounds: Rect,
        style: StrokeStyle,
    },
    Ellipse {
        bounds: Rect,
        style: StrokeStyle,
    },
    Freehand {
        points: Vec<Point>,
        style: StrokeStyle,
    },
    Text {
        position: Point,
        content: String,
        font_size: FontSize,
        color: Color,
    },
    Redaction {
        bounds: PixelRect,
        effect: Redaction,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redaction {
    Mosaic(MosaicSize),
    Blackout,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MosaicSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl MosaicSize {
    pub fn pixels(self) -> usize {
        match self {
            Self::Small => 8,
            Self::Medium => 16,
            Self::Large => 32,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FontSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl FontSize {
    pub fn pixels(self) -> f64 {
        match self {
            Self::Small => 24.,
            Self::Medium => 32.,
            Self::Large => 48.,
        }
    }
}
