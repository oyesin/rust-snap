pub mod annotation;

use crate::geometry::{Point, Rect};
use annotation::{Annotation, StrokeStyle};

const MIN_LENGTH: f64 = 8.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Arrow,
    Rectangle,
    Ellipse,
}

#[derive(Default)]
enum Mode {
    #[default]
    Selecting,
    Ready(Tool),
    Drawing {
        tool: Tool,
        start: Point,
        end: Point,
        style: StrokeStyle,
    },
}

#[derive(Default)]
pub struct Editor {
    mode: Mode,
    pub style: StrokeStyle,
    annotations: Vec<Annotation>,
    undone: Vec<Annotation>,
}

impl Editor {
    pub fn tool(&self) -> Option<Tool> {
        match self.mode {
            Mode::Selecting => None,
            Mode::Ready(tool) | Mode::Drawing { tool, .. } => Some(tool),
        }
    }

    pub fn locked(&self) -> bool {
        self.tool().is_some()
    }

    pub fn select_tool(&mut self, tool: Tool) {
        self.mode = Mode::Ready(tool);
    }

    pub fn begin(&mut self, start: Point) {
        if let Mode::Ready(tool) = self.mode {
            self.mode = Mode::Drawing {
                tool,
                start,
                end: start,
                style: self.style,
            };
        }
    }

    pub fn drag(&mut self, point: Point) {
        if let Mode::Drawing { end, .. } = &mut self.mode {
            *end = point;
        }
    }

    fn draft(&self) -> Option<Annotation> {
        let Mode::Drawing {
            tool,
            start,
            end,
            style,
        } = self.mode
        else {
            return None;
        };
        let bounds = Rect::between(start, end);
        match tool {
            Tool::Arrow if (end.x - start.x).hypot(end.y - start.y) >= MIN_LENGTH => {
                Some(Annotation::Arrow { start, end, style })
            }
            Tool::Rectangle if bounds.has_area() => Some(Annotation::Rectangle { bounds, style }),
            Tool::Ellipse if bounds.has_area() => Some(Annotation::Ellipse { bounds, style }),
            _ => None,
        }
    }

    pub fn preview(&self) -> impl Iterator<Item = Annotation> {
        self.annotations.iter().copied().chain(self.draft())
    }

    pub fn finish(&mut self) {
        if let Some(annotation) = self.draft() {
            self.annotations.push(annotation);
            self.undone.clear();
        }
        if let Mode::Drawing { tool, .. } = self.mode {
            self.mode = Mode::Ready(tool);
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
        }
    }

    pub fn redo(&mut self) {
        if self.can_redo()
            && let Some(annotation) = self.undone.pop()
        {
            self.annotations.push(annotation);
        }
    }
}
