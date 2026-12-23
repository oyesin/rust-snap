pub mod annotation;

use crate::geometry::Point;
use annotation::Annotation;

const MIN_LENGTH: f64 = 8.;

#[derive(Default)]
enum Mode {
    #[default]
    Selecting,
    Arrow,
    Drawing {
        start: Point,
        end: Point,
    },
}

#[derive(Default)]
pub struct Editor {
    mode: Mode,
    annotations: Vec<Annotation>,
}

impl Editor {
    pub fn locked(&self) -> bool {
        !matches!(self.mode, Mode::Selecting)
    }

    pub fn select_arrow(&mut self) {
        self.mode = Mode::Arrow;
    }

    pub fn begin(&mut self, start: Point) {
        if self.locked() {
            self.mode = Mode::Drawing { start, end: start };
        }
    }

    pub fn drag(&mut self, point: Point) {
        if let Mode::Drawing { end, .. } = &mut self.mode {
            *end = point;
        }
    }

    fn draft(&self) -> Option<Annotation> {
        if let Mode::Drawing { start, end } = self.mode
            && (end.x - start.x).hypot(end.y - start.y) >= MIN_LENGTH
        {
            return Some(Annotation::Arrow { start, end });
        }
        None
    }

    pub fn preview(&self) -> impl Iterator<Item = Annotation> {
        self.annotations.iter().copied().chain(self.draft())
    }

    pub fn finish(&mut self) {
        if let Some(arrow) = self.draft() {
            self.annotations.push(arrow);
        }
        if self.locked() {
            self.mode = Mode::Arrow;
        }
    }

    pub fn annotations(&self) -> &[Annotation] {
        &self.annotations
    }

    pub fn undo(&mut self) {
        if matches!(self.mode, Mode::Drawing { .. }) {
            self.mode = Mode::Arrow;
        } else {
            self.annotations.pop();
        }
    }
}
