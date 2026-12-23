use crate::geometry::{PixelMapping, PixelRect, Point, Rect};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Handle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

impl Handle {
    pub fn positions(r: Rect) -> [(Self, Point); 8] {
        let x = (r.left + r.right) / 2.;
        let y = (r.top + r.bottom) / 2.;
        [
            (Self::TopLeft, Point::new(r.left, r.top)),
            (Self::Top, Point::new(x, r.top)),
            (Self::TopRight, Point::new(r.right, r.top)),
            (Self::Right, Point::new(r.right, y)),
            (Self::BottomRight, Point::new(r.right, r.bottom)),
            (Self::Bottom, Point::new(x, r.bottom)),
            (Self::BottomLeft, Point::new(r.left, r.bottom)),
            (Self::Left, Point::new(r.left, y)),
        ]
    }

    fn hit(r: Rect, point: Point) -> Option<Self> {
        // 小选区的热区向内收窄，留出可拖动的中心。
        let radius = 6_f64
            .min((r.right - r.left) / 4.)
            .min((r.bottom - r.top) / 4.);
        Self::positions(r).into_iter().find_map(|(handle, center)| {
            ((center.x - point.x).abs() <= radius && (center.y - point.y).abs() <= radius)
                .then_some(handle)
        })
    }

    fn resize(
        self,
        original: PixelRect,
        (dx, dy): (isize, isize),
        image: (usize, usize),
    ) -> Option<PixelRect> {
        use Handle::*;
        let (mut left, mut top) = (original.x, original.y);
        let (mut right, mut bottom) = (left + original.width, top + original.height);
        match self {
            TopLeft | Left | BottomLeft => left = left.saturating_add_signed(dx),
            TopRight | Right | BottomRight => right = right.saturating_add_signed(dx).min(image.0),
            Top | Bottom => (),
        }
        match self {
            TopLeft | Top | TopRight => top = top.saturating_add_signed(dy),
            BottomLeft | Bottom | BottomRight => {
                bottom = bottom.saturating_add_signed(dy).min(image.1)
            }
            Left | Right => (),
        }
        // 沿用越过对边时的空选区行为。保留按下时的矩形，松手前可以回拖。
        (left < right && top < bottom).then(|| PixelRect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Selection {
    #[default]
    Empty,
    Drawing {
        anchor: Point,
        rect: Option<PixelRect>,
    },
    Selected(PixelRect),
    Moving {
        anchor: Point,
        original: PixelRect,
        rect: PixelRect,
    },
    Resizing {
        anchor: Point,
        original: PixelRect,
        handle: Handle,
        rect: Option<PixelRect>,
    },
}

impl Selection {
    pub fn pixels(self) -> Option<PixelRect> {
        match self {
            Self::Empty => None,
            Self::Drawing { rect, .. } | Self::Resizing { rect, .. } => rect,
            Self::Selected(rect) | Self::Moving { rect, .. } => Some(rect),
        }
    }

    pub fn down(&mut self, point: Point, mapping: PixelMapping) {
        let anchor = point.clamped(mapping.overlay);
        if let Self::Selected(original) = *self {
            let preview = mapping.logical_rect(original);
            if let Some(handle) = Handle::hit(preview, anchor) {
                *self = Self::Resizing {
                    anchor,
                    original,
                    handle,
                    rect: Some(original),
                };
                return;
            }
            if preview.contains(anchor) {
                *self = Self::Moving {
                    anchor,
                    original,
                    rect: original,
                };
                return;
            }
        }
        *self = Self::Drawing { anchor, rect: None };
    }

    pub fn drag(&mut self, point: Point, mapping: PixelMapping) {
        // 仅新建时将两条边向外取整。移动和缩放只对本次手势的总位移取整。
        match self {
            Self::Drawing { anchor, rect } => {
                *rect = Rect::between(*anchor, point.clamped(mapping.overlay))
                    .pixels(mapping.overlay, mapping.image);
            }
            Self::Moving {
                anchor,
                original,
                rect,
            } => {
                *rect = original.translated(mapping.pixel_delta(*anchor, point), mapping.image);
            }
            Self::Resizing {
                anchor,
                original,
                handle,
                rect,
            } => {
                *rect = handle.resize(
                    *original,
                    mapping.pixel_delta(*anchor, point),
                    mapping.image,
                );
            }
            Self::Empty | Self::Selected(_) => (),
        }
    }

    pub fn up(&mut self, point: Point, mapping: PixelMapping) {
        self.drag(point, mapping);
        *self = self.pixels().map_or(Self::Empty, Self::Selected);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Size;

    const SCREEN: PixelMapping = PixelMapping {
        overlay: Size {
            width: 100.,
            height: 80.,
        },
        image: (100, 80),
    };
    const BOX: PixelRect = PixelRect {
        x: 20,
        y: 15,
        width: 60,
        height: 50,
    };

    #[test]
    fn moving_fractional_selection_to_left_then_top_preserves_pixel_size() {
        let screen = PixelMapping {
            overlay: Size {
                width: 1000.,
                height: 800.,
            },
            image: (2000, 1600),
        };
        let dimensions = |s: Selection| {
            let p = s.pixels().unwrap();
            (p.width, p.height)
        };
        let mut s = Selection::Empty;
        s.down(Point::new(100.25, 100.25), screen);
        s.up(Point::new(475.25, 475.25), screen);
        let initial = dimensions(s);
        s.down(Point::new(200., 200.), screen);
        s.up(Point::new(0., 200.), screen);
        let left = dimensions(s);
        s.down(Point::new(150., 200.), screen);
        s.up(Point::new(150., 0.), screen);
        assert_eq!([initial, left, dimensions(s)], [(751, 751); 3]);
    }

    fn mappings() -> impl Iterator<Item = PixelMapping> {
        // 同一逻辑视图的 1×、1.25×、1.5×、2× 及不同轴比例。
        [
            (1200, 1000),
            (1500, 1250),
            (1800, 1500),
            (2400, 2000),
            (1500, 1500),
        ]
        .into_iter()
        .map(|image| PixelMapping {
            overlay: Size {
                width: 1200.,
                height: 1000.,
            },
            image,
        })
    }

    const ODD: PixelRect = PixelRect {
        x: 157,
        y: 131,
        width: 751,
        height: 751,
    };

    #[test]
    fn odd_dimensions_survive_every_edge_and_corner_at_each_scale() {
        for map in mappings() {
            let anchor = Point::new(300., 300.);
            for (mx, x) in [(0., 0), (anchor.x, ODD.x), (1200., map.image.0 - ODD.width)] {
                for (my, y) in [
                    (0., 0),
                    (anchor.y, ODD.y),
                    (1000., map.image.1 - ODD.height),
                ] {
                    let mut s = Selection::Selected(ODD);
                    s.down(anchor, map);
                    let target = Point::new(mx, my);
                    let expected = PixelRect { x, y, ..ODD };
                    s.drag(target, map);
                    assert_eq!(s.pixels(), Some(expected), "{map:?} {target:?}");
                    s.up(target, map);
                    assert_eq!(s, Selection::Selected(expected));
                }
            }
        }
    }

    #[test]
    fn hundred_round_trips_round_the_total_pixel_delta_only() {
        let start = Point::new(300., 300.);
        let end = Point::new(307.75, 289.75);
        for map in mappings() {
            let mut s = Selection::Selected(ODD);
            let moved = PixelRect {
                x: ODD.x + (7.75 * map.image.0 as f64 / 1200.).round() as usize,
                y: ODD.y - (10.25 * map.image.1 as f64 / 1000.).round() as usize,
                ..ODD
            };
            for _ in 0..100 {
                s.down(start, map);
                // 单步小于半个像素，逐帧取整会使整段移动丢失。
                for i in 1..=64 {
                    let t = i as f64 / 64.;
                    s.drag(Point::new(start.x + 7.75 * t, start.y - 10.25 * t), map);
                    let r = s.pixels().unwrap();
                    assert_eq!((r.width, r.height), (ODD.width, ODD.height));
                }
                assert_eq!(s.pixels(), Some(moved));
                s.up(end, map);
                assert_eq!(s, Selection::Selected(moved));
                s.down(end, map);
                s.up(start, map);
                assert_eq!(s, Selection::Selected(ODD));
            }
        }
    }

    #[test]
    fn handles_preserve_opposite_edges_at_one_pixel_and_clear_on_crossing() {
        for map in mappings() {
            let preview = map.logical_rect(ODD);
            for (handle, anchor) in Handle::positions(preview) {
                let mut s = Selection::Selected(ODD);
                s.down(anchor, map);
                s.drag(anchor, map);
                assert_eq!(s.pixels(), Some(ODD));

                let shrink_x = (ODD.width - 1) as f64;
                let shrink_y = (ODD.height - 1) as f64;
                let (x, width, dx) = if anchor.x == preview.left {
                    (ODD.x + ODD.width - 1, 1, shrink_x)
                } else if anchor.x == preview.right {
                    (ODD.x, 1, -shrink_x)
                } else {
                    (ODD.x, ODD.width, 0.)
                };
                let (y, height, dy) = if anchor.y == preview.top {
                    (ODD.y + ODD.height - 1, 1, shrink_y)
                } else if anchor.y == preview.bottom {
                    (ODD.y, 1, -shrink_y)
                } else {
                    (ODD.y, ODD.height, 0.)
                };
                let smallest = Point::new(
                    anchor.x + dx * map.overlay.width / map.image.0 as f64,
                    anchor.y + dy * map.overlay.height / map.image.1 as f64,
                );
                s.drag(smallest, map);
                let minimum = PixelRect {
                    x,
                    y,
                    width,
                    height,
                };
                assert_eq!(s.pixels(), Some(minimum), "{handle:?} {map:?}");
                let crossed = Point::new(2. * smallest.x - anchor.x, 2. * smallest.y - anchor.y);
                s.drag(crossed, map);
                assert_eq!(s.pixels(), None);
                s.up(smallest, map);
                assert_eq!(s, Selection::Selected(minimum));
                s = Selection::Selected(ODD);
                s.down(anchor, map);
                s.up(crossed, map);
                assert_eq!(s, Selection::Empty);
            }
        }
    }

    #[test]
    fn draws_in_all_directions_and_keeps_mouse_up_position() {
        for (x, y) in [(20., 15.), (20., 65.), (80., 15.), (80., 65.)] {
            let mut s = Selection::Empty;
            s.down(Point::new(x, y), SCREEN);
            assert!(s.pixels().is_none());
            s.drag(Point::new(50., 40.), SCREEN);
            assert_eq!(
                s.pixels().map(|r| SCREEN.logical_rect(r)),
                Some(Rect::between(Point::new(x, y), Point::new(50., 40.)))
            );
            s.up(Point::new(100. - x, 80. - y), SCREEN);
            assert_eq!(s, Selection::Selected(BOX));
        }
    }

    #[test]
    fn outside_click_replaces_selection_and_zero_area_clears_it() {
        let mut s = Selection::Selected(BOX);
        s.down(Point::new(2.25, 3.), SCREEN);
        s.up(Point::new(2.25, 60.), SCREEN);
        assert_eq!(s, Selection::Empty);
        s.down(Point::new(105., 90.), SCREEN);
        s.up(Point::new(-5., -10.), SCREEN);
        assert_eq!(
            s.pixels().map(|r| SCREEN.logical_rect(r)),
            Some(Rect {
                left: 0.,
                top: 0.,
                right: 100.,
                bottom: 80.
            })
        );
    }

    #[test]
    fn move_stops_at_edges_and_returns_to_original_position() {
        let mut s = Selection::Selected(BOX);
        s.down(Point::new(44., 35.), SCREEN);
        s.drag(Point::new(-100., -100.), SCREEN);
        assert_eq!(
            s.pixels().map(|r| SCREEN.logical_rect(r)),
            Some(Rect {
                left: 0.,
                top: 0.,
                right: 60.,
                bottom: 50.
            })
        );
        s.drag(Point::new(120., 110.), SCREEN);
        assert_eq!(
            s.pixels().map(|r| SCREEN.logical_rect(r)),
            Some(Rect {
                left: 40.,
                top: 30.,
                right: 100.,
                bottom: 80.
            })
        );
        s.up(Point::new(44., 35.), SCREEN);
        assert_eq!(s, Selection::Selected(BOX));
    }

    #[test]
    fn all_eight_handles_resize_only_their_edges_and_stop_at_screen() {
        for (x, y, left, top, right, bottom) in [
            (20., 15., 0, 0, 80, 65),
            (50., 15., 20, 0, 80, 65),
            (80., 15., 20, 0, 100, 65),
            (80., 40., 20, 15, 100, 65),
            (80., 65., 20, 15, 100, 80),
            (50., 65., 20, 15, 80, 80),
            (20., 65., 0, 15, 80, 80),
            (20., 40., 0, 15, 80, 65),
        ] {
            let mut s = Selection::Selected(BOX);
            s.down(Point::new(x, y), SCREEN);
            s.up(
                Point::new(
                    if x < 50. { -10. } else { 110. },
                    if y < 40. { -10. } else { 90. },
                ),
                SCREEN,
            );
            assert_eq!(
                s,
                Selection::Selected(PixelRect {
                    x: left,
                    y: top,
                    width: right - left,
                    height: bottom - top,
                })
            );
        }
    }

    #[test]
    fn handle_grab_offset_is_preserved_and_cannot_invert_rect() {
        let mut s = Selection::Selected(BOX);
        s.down(Point::new(22., 16.), SCREEN);
        s.drag(Point::new(30., 24.), SCREEN);
        assert_eq!(
            s.pixels().map(|r| SCREEN.logical_rect(r)),
            Some(Rect {
                left: 28.,
                top: 23.,
                ..SCREEN.logical_rect(BOX)
            })
        );
        s.up(Point::new(100., 80.), SCREEN);
        assert_eq!(s, Selection::Empty);
    }
}
