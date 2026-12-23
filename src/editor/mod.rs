pub mod annotation;

use crate::geometry::{PixelRect, Point, Rect};
use annotation::{Annotation, FontSize, MosaicSize, Redaction, StrokeStyle};

const MIN_LENGTH: f64 = 8.;
const SAMPLE_DISTANCE: f64 = 1.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Arrow,
    Rectangle,
    Ellipse,
    Freehand,
    Text,
    Mosaic,
    Blackout,
}

impl Tool {
    pub fn redaction(self, size: MosaicSize) -> Option<Redaction> {
        match self {
            Self::Mosaic => Some(Redaction::Mosaic(size)),
            Self::Blackout => Some(Redaction::Blackout),
            _ => None,
        }
    }
}

#[derive(Default)]
enum Mode {
    #[default]
    Selecting,
    Ready(Tool),
    Drawing {
        tool: Tool,
        start: Point,
        style: StrokeStyle,
        redaction: Option<Redaction>,
        draft: Option<Annotation>,
    },
    EditingText(Point),
}

#[derive(Default)]
pub struct Editor {
    mode: Mode,
    pub style: StrokeStyle,
    pub font_size: FontSize,
    pub mosaic_size: MosaicSize,
    annotations: Vec<Annotation>,
    undone: Vec<Annotation>,
    revision: usize,
}

impl Editor {
    pub fn tool(&self) -> Option<Tool> {
        match self.mode {
            Mode::Selecting => None,
            Mode::Ready(tool) | Mode::Drawing { tool, .. } => Some(tool),
            Mode::EditingText(_) => Some(Tool::Text),
        }
    }

    pub fn locked(&self) -> bool {
        self.tool().is_some()
    }

    pub fn can_export(&self) -> bool {
        !matches!(
            self.mode,
            Mode::EditingText(_)
                | Mode::Drawing {
                    tool: Tool::Freehand | Tool::Mosaic | Tool::Blackout,
                    ..
                }
        )
    }

    pub fn text_position(&self) -> Option<Point> {
        match self.mode {
            Mode::EditingText(point) => Some(point),
            _ => None,
        }
    }

    pub fn select_tool(&mut self, tool: Tool) {
        self.mode = Mode::Ready(tool);
    }

    pub fn begin(&mut self, start: Point) {
        let Mode::Ready(tool) = self.mode else { return };
        if tool == Tool::Text {
            self.mode = Mode::EditingText(start);
            return;
        }
        let style = self.style;
        self.mode = Mode::Drawing {
            tool,
            start,
            style,
            redaction: tool.redaction(self.mosaic_size),
            draft: (tool == Tool::Freehand).then(|| Annotation::Freehand {
                points: vec![start],
                style,
            }),
        };
    }

    pub fn drag(&mut self, end: Point) {
        let Mode::Drawing {
            tool,
            start,
            style,
            redaction,
            draft,
        } = &mut self.mode
        else {
            return;
        };
        if let Some(Annotation::Freehand { points, .. }) = draft {
            // 相对上一个保留点累计位移，慢速移动的小步长不会被一直丢弃。
            let last = points.last().unwrap();
            if (end.x - last.x).hypot(end.y - last.y) >= SAMPLE_DISTANCE {
                points.push(end);
            }
            return;
        }
        let (start, style) = (*start, *style);
        let bounds = Rect::between(start, end);
        // 输入端点已限制在选区内。向外取整以覆盖拖动矩形触及的所有像素。
        if let Some(effect) = *redaction {
            *draft = bounds.has_area().then(|| {
                let (x, y) = (bounds.left.floor() as usize, bounds.top.floor() as usize);
                Annotation::Redaction {
                    bounds: PixelRect {
                        x,
                        y,
                        width: bounds.right.ceil() as usize - x,
                        height: bounds.bottom.ceil() as usize - y,
                    },
                    effect,
                }
            });
            return;
        }
        *draft = match tool {
            Tool::Arrow if (end.x - start.x).hypot(end.y - start.y) >= MIN_LENGTH => {
                Some(Annotation::Arrow { start, end, style })
            }
            Tool::Rectangle if bounds.has_area() => Some(Annotation::Rectangle { bounds, style }),
            Tool::Ellipse if bounds.has_area() => Some(Annotation::Ellipse { bounds, style }),
            _ => None,
        };
    }

    pub fn draft(&self) -> Option<&Annotation> {
        match &self.mode {
            Mode::Drawing { draft, .. } => draft.as_ref(),
            _ => None,
        }
    }

    pub fn preview(&self) -> impl Iterator<Item = &Annotation> {
        self.annotations.iter().chain(self.draft())
    }

    pub fn revision(&self) -> usize {
        self.revision
    }

    fn commit(&mut self, annotation: Annotation) {
        self.annotations.push(annotation);
        self.undone.clear();
        self.revision += 1;
    }

    pub fn finish(&mut self) {
        if let Mode::Drawing {
            tool,
            ref mut draft,
            ..
        } = self.mode
        {
            let annotation = draft.take();
            self.mode = Mode::Ready(tool);
            if let Some(annotation) = annotation {
                self.commit(annotation);
            }
        }
    }

    pub fn end_text(&mut self, content: Option<String>) {
        if let Mode::EditingText(position) = self.mode {
            self.mode = Mode::Ready(Tool::Text);
            if let Some(content) = content.filter(|s| !s.trim().is_empty()) {
                self.commit(Annotation::Text {
                    position,
                    content,
                    font_size: self.font_size,
                    color: self.style.color,
                });
            }
        }
    }

    pub fn annotations(&self) -> &[Annotation] {
        &self.annotations
    }

    pub fn can_undo(&self) -> bool {
        matches!(self.mode, Mode::Drawing { .. }) || !self.annotations.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !matches!(self.mode, Mode::Drawing { .. }) && !self.undone.is_empty()
    }

    pub fn undo(&mut self) {
        if let Mode::Drawing { tool, .. } = self.mode {
            self.mode = Mode::Ready(tool);
        } else if let Some(annotation) = self.annotations.pop() {
            self.undone.push(annotation);
            self.revision += 1;
        }
    }

    pub fn redo(&mut self) {
        if self.can_redo()
            && let Some(annotation) = self.undone.pop()
        {
            self.annotations.push(annotation);
            self.revision += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use annotation::{Color, LineWidth};

    #[test]
    fn freehand_filters_jitter_accumulates_slow_steps_and_snapshots_style() {
        let mut editor = Editor::default();
        editor.select_tool(Tool::Freehand);
        let start = Point::new(2., 4.);
        editor.begin(start);
        editor.style.width = LineWidth::Thick;
        for x in [2., 2., 2.25, 2.5, 2.75, 3., 210., 210.] {
            editor.drag(Point::new(x, 4.));
        }
        let stroke = Annotation::Freehand {
            points: vec![start, Point::new(3., 4.), Point::new(210., 4.)],
            style: StrokeStyle::default(),
        };
        assert_eq!(editor.preview().collect::<Vec<_>>(), [&stroke]);
        assert!(editor.annotations().is_empty());
        editor.finish();
        editor.finish();
        assert_eq!(editor.annotations(), [stroke]);
        editor.undo();
        assert!(editor.annotations().is_empty());
        editor.begin(start);
        editor.undo();
        editor.finish();
        assert!(editor.can_redo());
    }

    #[test]
    fn mixed_strokes_and_text_are_atomic_and_cancel_keeps_redo() {
        let mut editor = Editor::default();
        let at = Point::new(10.5, 3.);
        for tool in [Tool::Arrow, Tool::Rectangle, Tool::Freehand, Tool::Text] {
            editor.select_tool(tool);
            editor.begin(at);
            editor.drag(Point::new(100., 40.));
            editor.finish();
        }
        assert_eq!(editor.text_position(), Some(at));
        assert_eq!(editor.preview().count(), 3);
        editor.style.color = Color::Green;
        editor.font_size = FontSize::Large;
        let content = "  Rust 截图工具 3840×2160\n第二行".to_owned();
        editor.end_text(Some(content.clone()));
        let history = editor.annotations().to_vec();
        assert_eq!(history.len(), 4);
        assert_eq!(
            history[3],
            Annotation::Text {
                position: at,
                content,
                font_size: FontSize::Large,
                color: Color::Green
            }
        );
        for n in (0..4).rev() {
            editor.undo();
            assert_eq!(editor.annotations(), &history[..n]);
        }
        for draft in [None, Some(String::new()), Some("  \n\t".into())] {
            editor.begin(at);
            editor.end_text(draft);
            assert!(editor.can_redo());
            assert!(editor.annotations().is_empty());
        }
        for n in 1..=4 {
            editor.redo();
            assert_eq!(editor.annotations(), &history[..n]);
        }
        editor.undo();
        editor.begin(at);
        editor.end_text(Some("新内容".into()));
        assert!(!editor.can_redo());
    }
}
