//! Rectangles in points, origin at the top left.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

pub const fn pt(x: f32, y: f32) -> Pt {
    Pt { x, y }
}

impl Pt {
    pub fn dist(self, o: Pt) -> f32 {
        (self.x - o.x).hypot(self.y - o.y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub const fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

impl Rect {
    /// The rectangle between two opposite corners, in any order.
    pub fn span(a: Pt, b: Pt) -> Rect {
        rect(
            a.x.min(b.x),
            a.y.min(b.y),
            (a.x - b.x).abs(),
            (a.y - b.y).abs(),
        )
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn origin(self) -> Pt {
        pt(self.x, self.y)
    }

    pub fn center(self) -> Pt {
        pt(self.x + self.w / 2., self.y + self.h / 2.)
    }

    pub fn area(self) -> f32 {
        self.w * self.h
    }

    pub fn is_empty(self) -> bool {
        self.w <= 0. || self.h <= 0.
    }

    pub fn contains(self, p: Pt) -> bool {
        p.x >= self.x && p.y >= self.y && p.x <= self.right() && p.y <= self.bottom()
    }

    /// Whether `o` lies inside, give or take `slack` on every side.
    pub fn covers(self, o: Rect, slack: f32) -> bool {
        o.x >= self.x - slack
            && o.y >= self.y - slack
            && o.right() <= self.right() + slack
            && o.bottom() <= self.bottom() + slack
    }

    pub fn grow(self, dx: f32, dy: f32) -> Rect {
        rect(self.x - dx, self.y - dy, self.w + 2. * dx, self.h + 2. * dy)
    }

    pub fn shift(self, dx: f32, dy: f32) -> Rect {
        rect(self.x + dx, self.y + dy, self.w, self.h)
    }

    pub fn scale(self, k: f32) -> Rect {
        rect(self.x * k, self.y * k, self.w * k, self.h * k)
    }

    pub fn union(self, o: Rect) -> Rect {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        rect(
            x,
            y,
            self.right().max(o.right()) - x,
            self.bottom().max(o.bottom()) - y,
        )
    }

    /// The common part; zero sized where the two do not meet.
    pub fn intersect(self, o: Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        rect(
            x,
            y,
            (self.right().min(o.right()) - x).max(0.),
            (self.bottom().min(o.bottom()) - y).max(0.),
        )
    }

    /// The smallest whole-point rectangle around this one.
    pub fn round_out(self) -> Rect {
        let (x, y) = (self.x.floor(), self.y.floor());
        rect(x, y, self.right().ceil() - x, self.bottom().ceil() - y)
    }
}
