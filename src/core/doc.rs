//! What was done to a capture: crop, annotations, backdrop. The picture
//! itself is never changed, so everything can be edited again later.
//!
//! An annotation draws itself as a list of `Op`s. The editor paints them with
//! GPUI and the export with CoreGraphics, so the two cannot drift apart.

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use crate::color::ink_on;
use crate::geom::{pt, rect, Pt, Rect};
use crate::mac::draw::text_width;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tool {
    Rect,
    Oval,
    Arrow,
    Pen,
    Text,
    Number,
    Mark,
    Spot,
    Blur,
    Rule,
}

/// What a rectangle has inside its line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fill {
    #[default]
    None,
    Half,
    Full,
}

/// What is behind a text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Label {
    /// A box with a tail that points at something.
    Bubble,
    #[default]
    Box,
    Nothing,
}

/// How shapes look beyond their color and size. Every part is for one tool,
/// and the others pay no attention to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    /// Of a rectangle: right angles instead of round corners, and its inside.
    pub square: bool,
    pub fill: Fill,
    /// Of a spotlight: a line around it.
    pub line: bool,
    /// Of a text.
    pub label: Label,
    /// Of a number: it points at something.
    pub arrow: bool,
}

/// Where an annotation is, in points of the original picture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Form {
    Box(Rect),
    Line(Pt, Pt),
    Path(Vec<Pt>),
    /// Centre and number.
    Number(Pt, u32),
    /// Top left and text.
    Text(Pt, String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub tool: Tool,
    pub form: Form,
    /// `0xrrggbb`
    pub color: u32,
    /// Line width. Text and numbers grow with it; of a blur it is the strength.
    pub size: f32,
    #[serde(default)]
    pub style: Style,
    /// What the tail of a bubble or the arrow of a number points at, once it
    /// was moved.
    #[serde(default)]
    pub tail: Option<Pt>,
    /// How wide a text may be before it goes on in the next line.
    #[serde(default)]
    pub wide: Option<f32>,
    /// Picks the pixels a blur is made of.
    pub seed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Backdrop {
    pub color: u32,
    pub pad: f32,
    pub round: f32,
    /// Shadow, 0 to 100.
    pub shade: f32,
}

impl Backdrop {
    pub fn new(color: u32) -> Self {
        Backdrop {
            color,
            pad: 48.,
            round: 12.,
            shade: 40.,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Doc {
    pub crop: Rect,
    pub shapes: Vec<Shape>,
    pub backdrop: Option<Backdrop>,
}

/// A piece of an outline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Move(Pt),
    Line(Pt),
    /// End, then control point.
    Quad(Pt, Pt),
    /// End, then the two control points.
    Cubic(Pt, Pt, Pt),
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Fill(Vec<Seg>, u32),
    /// Filled with only `TINT` of the color.
    Tint(Vec<Seg>, u32),
    /// Round joins and ends.
    Stroke(Vec<Seg>, f32, u32),
    /// Semibold text. `at` is its middle height at the left edge, or its
    /// centre when `center`.
    Text {
        at: Pt,
        center: bool,
        size: f32,
        text: String,
        color: u32,
    },
}

/// How much of its color a half filled rectangle has.
pub const TINT: f32 = 0.4;
/// How round the corners of a spotlight are.
pub const SPOT: f32 = 6.;

/// Length of a curve's handle for a quarter circle of radius 1.
const ARC: f32 = 0.552_285;

pub fn round_rect(r: Rect, radius: f32) -> Vec<Seg> {
    let q = radius.min(r.w / 2.).min(r.h / 2.).max(0.);
    let c = q * (1. - ARC);
    let (x, y, x2, y2) = (r.x, r.y, r.right(), r.bottom());
    vec![
        Seg::Move(pt(x + q, y)),
        Seg::Line(pt(x2 - q, y)),
        Seg::Cubic(pt(x2, y + q), pt(x2 - c, y), pt(x2, y + c)),
        Seg::Line(pt(x2, y2 - q)),
        Seg::Cubic(pt(x2 - q, y2), pt(x2, y2 - c), pt(x2 - c, y2)),
        Seg::Line(pt(x + q, y2)),
        Seg::Cubic(pt(x, y2 - q), pt(x + c, y2), pt(x, y2 - c)),
        Seg::Line(pt(x, y + q)),
        Seg::Cubic(pt(x + q, y), pt(x, y + c), pt(x + c, y)),
        Seg::Close,
    ]
}

pub fn oval(r: Rect) -> Vec<Seg> {
    let (c, rx, ry) = (r.center(), r.w / 2., r.h / 2.);
    let (ax, ay) = (rx * ARC, ry * ARC);
    vec![
        Seg::Move(pt(c.x + rx, c.y)),
        Seg::Cubic(
            pt(c.x, c.y + ry),
            pt(c.x + rx, c.y + ay),
            pt(c.x + ax, c.y + ry),
        ),
        Seg::Cubic(
            pt(c.x - rx, c.y),
            pt(c.x - ax, c.y + ry),
            pt(c.x - rx, c.y + ay),
        ),
        Seg::Cubic(
            pt(c.x, c.y - ry),
            pt(c.x - rx, c.y - ay),
            pt(c.x - ax, c.y - ry),
        ),
        Seg::Cubic(
            pt(c.x + rx, c.y),
            pt(c.x + ax, c.y - ry),
            pt(c.x + rx, c.y - ay),
        ),
        Seg::Close,
    ]
}

/// A rectangle with a line of width `k` and what is inside it.
fn block(r: Rect, k: f32, square: bool, fill: Fill, color: u32) -> Vec<Op> {
    // As round inside a thick line as in a thin one, but no box turns into a pill.
    let round = (8. + k / 2.).min(r.w.min(r.h) * 0.3);
    let body = round_rect(r, if square { 0. } else { round });
    let mut ops = match fill {
        Fill::None => Vec::new(),
        Fill::Half => vec![Op::Tint(body.clone(), color)],
        Fill::Full => vec![Op::Fill(body.clone(), color)],
    };
    ops.push(if square {
        Op::Fill(frame(r, k), color)
    } else {
        Op::Stroke(body, k, color)
    });
    ops
}

/// The line around `r` as an area: a stroke would round its corners.
fn frame(r: Rect, k: f32) -> Vec<Seg> {
    let mut out = Vec::with_capacity(10);
    let mut turn = |corners: [(f32, f32); 4]| {
        let [first, rest @ ..] = corners.map(|(x, y)| pt(x, y));
        out.push(Seg::Move(first));
        out.extend(rest.map(Seg::Line));
        out.push(Seg::Close);
    };
    let (a, b) = (r.grow(k / 2., k / 2.), r.grow(-k / 2., -k / 2.));
    let (x, y, x2, y2) = (a.x, a.y, a.right(), a.bottom());
    turn([(x, y), (x2, y), (x2, y2), (x, y2)]);
    if b.w > 0. && b.h > 0. {
        // The other way around, which leaves it empty.
        let (x, y, x2, y2) = (b.x, b.y, b.right(), b.bottom());
        turn([(x, y), (x, y2), (x2, y2), (x2, y)]);
    }
    out
}

/// Font size of a text label for a line width.
pub fn text_size(size: f32) -> f32 {
    11. + size * 2.
}

/// The label around a text: half a letter of room at the sides.
pub fn text_box(at: Pt, text: &str, size: f32, wide: Option<f32>) -> Rect {
    let f = text_size(size);
    let w = wide.unwrap_or_else(|| text_width(text, f) + f);
    let more = wrap(text, f, wide).len() - 1;
    rect(at.x, at.y, w, f * (1.7 + LEADING * more as f32))
}

/// From one line of a text to the next, in font sizes.
const LEADING: f32 = 1.3;

/// The lines of a text in a label `wide` across: broken between words, and
/// inside of one only when it is wider than the label.
fn wrap(text: &str, f: f32, wide: Option<f32>) -> Vec<String> {
    let Some(room) = wide.map(|w| w - f + 0.5) else {
        return vec![text.to_string()];
    };
    let (mut out, mut line) = (Vec::new(), String::new());
    for word in text.split(' ') {
        let longer = if line.is_empty() {
            word.to_string()
        } else {
            format!("{line} {word}")
        };
        if text_width(&longer, f) <= room {
            line = longer;
            continue;
        }
        if !line.is_empty() {
            out.push(std::mem::take(&mut line));
        }
        for letter in word.graphemes(true) {
            let longer = format!("{line}{letter}");
            if !line.is_empty() && text_width(&longer, f) > room {
                out.push(std::mem::replace(&mut line, letter.to_string()));
            } else {
                line = longer;
            }
        }
    }
    out.push(line);
    out
}

/// The tail of a bubble, from the side of `r` that `tip` is furthest beyond.
/// None when it points into the box.
fn tail(r: Rect, tip: Pt, f: f32) -> Option<Vec<Seg>> {
    if r.contains(tip) {
        return None;
    }
    let beyond = |v: f32, from: f32, to: f32| (from - v).max(v - to);
    let upright = beyond(tip.y, r.y, r.bottom()) >= beyond(tip.x, r.x, r.right());
    // Along the side it leaves, and away from it.
    let turn = |p: Pt| if upright { p } else { pt(p.y, p.x) };
    let (from, to, tip) = (turn(r.origin()), turn(pt(r.right(), r.bottom())), turn(tip));
    let y = if tip.y < from.y {
        from.y + 1.
    } else {
        to.y - 1.
    };
    // The foot is under the tip, a little towards the middle, and wider for a
    // slanted tail, which would look thin.
    let place = |half: f32| {
        let (low, high) = (from.x + half + 4., to.x - half - 4.);
        (tip.x + ((from.x + to.x) / 2. - tip.x) * 0.25).clamp(low, high.max(low))
    };
    let (half, most) = (f * 0.55, (to.x - from.x) / 2. - 4.);
    let slant = pt(place(half), y).dist(tip) / (tip.y - y).abs().max(1.);
    let half = (half * slant).min(most);
    let x = place(half);
    let mix = |a: Pt, b: Pt, part: f32| pt(a.x + (b.x - a.x) * part, a.y + (b.y - a.y) * part);
    let (a, b, middle) = (pt(x - half, y), pt(x + half, y), pt(x, y));
    let bend = |from: Pt| turn(mix(mix(from, middle, 0.35), tip, 0.35));
    Some(vec![
        Seg::Move(turn(a)),
        Seg::Quad(turn(tip), bend(a)),
        Seg::Quad(turn(b), bend(b)),
        Seg::Close,
    ])
}

fn number_radius(size: f32) -> f32 {
    9. + size
}

/// Distance from `p` to the line between `a` and `b`.
fn off_line(p: Pt, a: Pt, b: Pt) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len = dx * dx + dy * dy;
    let t = if len == 0. {
        0.
    } else {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / len).clamp(0., 1.)
    };
    p.dist(pt(a.x + t * dx, a.y + t * dy))
}

impl Shape {
    pub fn bounds(&self) -> Rect {
        match &self.form {
            Form::Box(r) => *r,
            Form::Line(a, b) => Rect::span(*a, *b),
            Form::Path(points) => points
                .iter()
                .map(|p| rect(p.x, p.y, 0., 0.))
                .reduce(Rect::union)
                .unwrap_or_default(),
            Form::Number(p, _) => {
                let r = number_radius(self.size);
                rect(p.x, p.y, 0., 0.).grow(r, r)
            }
            Form::Text(at, text) => text_box(*at, text, self.size, self.wide),
        }
    }

    /// What fills the inside of the outline.
    fn inside(&self) -> Fill {
        match self.tool {
            Tool::Rect => self.style.fill,
            _ => Fill::None,
        }
    }

    /// What the bubble of a text or the arrow of a number points at: until it
    /// is moved, just below the one and to the right of the other.
    fn tip(&self) -> Option<Pt> {
        let r = self.bounds();
        let near = match self.tool {
            Tool::Text if self.style.label == Label::Bubble => {
                pt(r.x + r.w * 0.38, r.bottom() + text_size(self.size) * 0.9)
            }
            Tool::Number if self.style.arrow => pt(r.right() + r.w * 1.2, r.center().y),
            _ => return None,
        };
        Some(self.tail.unwrap_or(near))
    }

    /// Whether a click at `p` takes this annotation. Hollow ones are taken by
    /// their outline only, so what they surround stays reachable.
    pub fn hit(&self, p: Pt, slack: f32) -> bool {
        match &self.form {
            Form::Box(r) if matches!(self.tool, Tool::Rect | Tool::Oval) => {
                let near = slack + self.size / 2.;
                let hollow = self.inside() == Fill::None && r.grow(-near, -near).contains(p);
                r.grow(near, near).contains(p) && !hollow
            }
            Form::Line(a, b) => off_line(p, *a, *b) < slack + self.size,
            Form::Path(points) => points
                .windows(2)
                .any(|l| off_line(p, l[0], l[1]) < slack + self.size),
            _ => {
                let r = self.bounds();
                let on_tail = |tip| off_line(p, r.center(), tip) < slack;
                r.contains(p) || self.tip().is_some_and(on_tail)
            }
        }
    }

    /// The points that can be dragged to change the form.
    pub fn handles(&self) -> Vec<Pt> {
        match &self.form {
            Form::Box(r) => vec![
                pt(r.x, r.y),
                pt(r.right(), r.y),
                pt(r.x, r.bottom()),
                pt(r.right(), r.bottom()),
            ],
            Form::Line(a, b) => vec![*a, *b],
            Form::Text(..) => {
                let (r, y) = (self.bounds(), self.bounds().center().y);
                let sides = [pt(r.x, y), pt(r.right(), y)];
                sides.into_iter().chain(self.tip()).collect()
            }
            _ => self.tip().into_iter().collect(),
        }
    }

    pub fn moved(&self, dx: f32, dy: f32) -> Shape {
        let go = |p: Pt| pt(p.x + dx, p.y + dy);
        let form = match &self.form {
            Form::Box(r) => Form::Box(r.shift(dx, dy)),
            Form::Line(a, b) => Form::Line(go(*a), go(*b)),
            Form::Path(points) => Form::Path(points.iter().map(|p| go(*p)).collect()),
            Form::Number(p, n) => Form::Number(go(*p), *n),
            Form::Text(p, s) => Form::Text(go(*p), s.clone()),
        };
        Shape {
            form,
            tail: self.tail.map(go),
            ..self.clone()
        }
    }

    /// Handle `i` dragged to `p`; the opposite one stays.
    pub fn stretched(&self, i: usize, p: Pt) -> Shape {
        let mut out = self.clone();
        match (&mut out.form, i) {
            (Form::Line(a, _), 0) => *a = p,
            (Form::Line(_, b), _) => *b = p,
            (Form::Box(r), _) => {
                if let Some(far) = self.handles().get(3 - i.min(3)) {
                    *r = Rect::span(*far, p);
                }
            }
            (Form::Text(..), 2) | (Form::Number(..), _) => out.tail = Some(p),
            (Form::Text(at, text), _) => {
                let (r, f) = (self.bounds(), text_size(self.size));
                let (least, all) = (f * 3., text_width(text, f) + f);
                let w = if i == 0 { r.right() - p.x } else { p.x - r.x };
                let w = w.clamp(least.min(all), all);
                if i == 0 {
                    at.x = r.right() - w;
                }
                // As wide as the text, it has no width of its own.
                out.wide = (w < all).then_some(w);
            }
            _ => {}
        }
        out
    }

    /// What to draw. Highlighter, blur and spotlight work on the picture's
    /// pixels instead; only the line around a spotlight is here.
    pub fn ops(&self) -> Vec<Op> {
        let (c, k) = (self.color, self.size);
        match (&self.form, self.tool) {
            (Form::Box(r), Tool::Rect) => block(*r, k, self.style.square, self.inside(), c),
            (Form::Box(r), Tool::Spot) if self.style.line => {
                vec![Op::Stroke(round_rect(*r, SPOT), k, c)]
            }
            (Form::Box(r), Tool::Oval) => vec![Op::Stroke(oval(*r), k, c)],
            (Form::Path(p), _) => pen(p).map_or(Vec::new(), |s| vec![Op::Stroke(s, k, c)]),
            (Form::Line(a, b), Tool::Rule) => rule(*a, *b, c),
            (Form::Line(a, b), _) => {
                let s = arrow(*a, *b, k);
                vec![Op::Fill(s.clone(), c), Op::Stroke(s, 2., c)]
            }
            (Form::Number(at, n), _) => {
                let mut ops = Vec::new();
                if let Some(tip) = self.tip().filter(|t| t.dist(*at) > number_radius(k)) {
                    let s = arrow(*at, tip, 1.5 + k / 4.);
                    ops.extend([Op::Fill(s.clone(), c), Op::Stroke(s, 2., c)]);
                }
                ops.push(Op::Fill(oval(self.bounds()), c));
                ops.push(Op::Text {
                    at: *at,
                    center: true,
                    size: number_radius(k) + 3.,
                    text: n.to_string(),
                    color: ink_on(c),
                });
                ops
            }
            (Form::Text(at, text), _) => {
                let (r, f) = (self.bounds(), text_size(k));
                let bare = self.style.label == Label::Nothing;
                let mut ops = Vec::new();
                if !bare {
                    ops.push(Op::Fill(round_rect(r, 6.), c));
                    let tail = self.tip().and_then(|tip| tail(r, tip, f));
                    ops.extend(tail.map(|t| Op::Fill(t, c)));
                }
                let lines = wrap(text, f, self.wide).into_iter().enumerate();
                ops.extend(lines.map(|(i, text)| Op::Text {
                    at: pt(at.x + f / 2., at.y + f * (0.85 + LEADING * i as f32)),
                    center: false,
                    size: f,
                    text,
                    color: if bare { c } else { ink_on(c) },
                }));
                ops
            }
            _ => Vec::new(),
        }
    }
}

/// A smooth line through hand-drawn points.
fn pen(p: &[Pt]) -> Option<Vec<Seg>> {
    let mut out = vec![Seg::Move(*p.first()?)];
    for l in p.windows(2) {
        let mid = pt((l[0].x + l[1].x) / 2., (l[0].y + l[1].y) / 2.);
        out.push(Seg::Quad(mid, l[0]));
    }
    out.push(Seg::Line(*p.last()?));
    Some(out)
}

/// A tail that starts thin and a head sized to the line.
fn arrow(a: Pt, b: Pt, k: f32) -> Vec<Seg> {
    let len = a.dist(b);
    if len == 0. {
        return Vec::new();
    }
    let head = len.min(9. + k * 3.5);
    let (wing, neck) = (head * 0.55, k * 0.75);
    let (ux, uy) = ((b.x - a.x) / len, (b.y - a.y) / len);
    let at = |x: f32, y: f32| pt(a.x + ux * x - uy * y, a.y + uy * x + ux * y);
    let outline = [
        (0., -0.5),
        (len - head, -neck),
        (len - head - 2., -wing),
        (len, 0.),
        (len - head - 2., wing),
        (len - head, neck),
        (0., 0.5),
    ];
    let mut out = vec![Seg::Move(at(outline[0].0, outline[0].1))];
    out.extend(outline[1..].iter().map(|(x, y)| Seg::Line(at(*x, *y))));
    out.push(Seg::Close);
    out
}

/// A measured distance: the line, its end marks and the number of points.
pub fn rule(a: Pt, b: Pt, color: u32) -> Vec<Op> {
    let flat = a.y == b.y;
    let mut line = vec![Seg::Move(a), Seg::Line(b)];
    for p in [a, b] {
        let (dx, dy) = if flat { (0., 4.) } else { (4., 0.) };
        line.push(Seg::Move(pt(p.x - dx, p.y - dy)));
        line.push(Seg::Line(pt(p.x + dx, p.y + dy)));
    }
    let text = format!("{}px", a.dist(b).round());
    let w = text_width(&text, 12.) + 10.;
    let mid = pt((a.x + b.x) / 2., (a.y + b.y) / 2.);
    let tag = if flat {
        rect(mid.x - w / 2., mid.y + 7., w, 18.)
    } else {
        rect(mid.x + 8., mid.y - 9., w, 18.)
    };
    vec![
        Op::Stroke(line, 1.5, color),
        Op::Fill(round_rect(tag, 5.), color),
        Op::Text {
            at: tag.center(),
            center: true,
            size: 12.,
            text,
            color: ink_on(color),
        },
    ]
}

impl Doc {
    pub fn new(w: f32, h: f32) -> Doc {
        Doc {
            crop: rect(0., 0., w, h),
            shapes: Vec::new(),
            backdrop: None,
        }
    }

    pub fn pad(&self) -> f32 {
        self.backdrop.map_or(0., |b| b.pad)
    }

    /// Size of the finished picture, in points.
    pub fn size(&self) -> (f32, f32) {
        let pad = 2. * self.pad();
        (self.crop.w + pad, self.crop.h + pad)
    }

    pub fn boxes(&self, tool: Tool) -> impl Iterator<Item = Rect> + '_ {
        self.shapes.iter().filter_map(move |s| match s.form {
            Form::Box(r) if s.tool == tool => Some(r),
            _ => None,
        })
    }

    /// Where the picture cannot be seen any more, so its text must not be either.
    pub fn hidden(&self) -> Vec<Rect> {
        let full = self.shapes.iter().filter(|s| s.inside() == Fill::Full);
        self.boxes(Tool::Blur)
            .chain(full.map(Shape::bounds))
            .collect()
    }
}

/// The part of `area` outside all `holes`, as rectangles that do not overlap:
/// what a spotlight darkens.
pub fn outside(area: Rect, holes: &[Rect]) -> Vec<Rect> {
    let holes: Vec<Rect> = holes
        .iter()
        .map(|h| h.intersect(area))
        .filter(|h| !h.is_empty())
        .collect();
    let mut ys = vec![area.y, area.bottom()];
    ys.extend(holes.iter().flat_map(|h| [h.y, h.bottom()]));
    ys.sort_by(f32::total_cmp);
    ys.dedup();
    let mut out: Vec<Rect> = Vec::new();
    for band in ys.windows(2) {
        let (y, h) = (band[0], band[1] - band[0]);
        let mut across: Vec<Rect> = holes
            .iter()
            .copied()
            .filter(|r| r.y <= y && r.bottom() >= band[1])
            .collect();
        across.sort_by(|a, b| a.x.total_cmp(&b.x));
        let mut x = area.x;
        for r in across {
            if r.x > x {
                out.push(rect(x, y, r.x - x, h));
            }
            x = x.max(r.right());
        }
        if x < area.right() {
            out.push(rect(x, y, area.right() - x, h));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(tool: Tool, form: Form) -> Shape {
        Shape {
            tool,
            form,
            color: 0xf0442e,
            size: 3.,
            style: Style::default(),
            tail: None,
            wide: None,
            seed: 0,
        }
    }

    fn filled(fill: Fill) -> Style {
        Style {
            fill,
            ..Style::default()
        }
    }

    #[test]
    fn hollow_shapes_are_taken_by_their_outline() {
        let s = shape(Tool::Rect, Form::Box(rect(10., 10., 100., 60.)));
        assert!(s.hit(pt(10., 40.), 7.) && s.hit(pt(4., 40.), 7.));
        assert!(!s.hit(pt(60., 40.), 7.));
        let thick = Shape { size: 20., ..s };
        assert!(thick.hit(pt(26., 40.), 7.), "all of a thick line takes it");
        let style = filled(Fill::Half);
        let full = Shape { style, ..thick };
        assert!(full.hit(pt(60., 40.), 7.), "and all of a filled one");
        let m = shape(Tool::Blur, Form::Box(rect(10., 10., 100., 60.)));
        assert!(m.hit(pt(60., 40.), 7.));
    }

    #[test]
    fn lines_are_taken_along_their_length_only() {
        let s = shape(Tool::Arrow, Form::Line(pt(0., 0.), pt(100., 0.)));
        assert!(s.hit(pt(50., 8.), 7.) && !s.hit(pt(50., 12.), 7.));
        assert!(!s.hit(pt(120., 0.), 7.));
        let dot = shape(Tool::Arrow, Form::Line(pt(5., 5.), pt(5., 5.)));
        assert!(dot.hit(pt(6., 6.), 7.));
        assert_eq!(dot.ops()[0], Op::Fill(vec![], 0xf0442e));
    }

    #[test]
    fn dragging_a_corner_past_the_opposite_one_flips_the_box() {
        let s = shape(Tool::Rect, Form::Box(rect(10., 10., 20., 20.)));
        let f = s.stretched(3, pt(0., 5.));
        assert_eq!(f.form, Form::Box(rect(0., 5., 10., 5.)));
        let l = shape(Tool::Arrow, Form::Line(pt(0., 0.), pt(9., 9.)));
        assert_eq!(
            l.stretched(0, pt(3., 4.)).form,
            Form::Line(pt(3., 4.), pt(9., 9.))
        );
    }

    #[test]
    fn spotlight_darkens_everything_once() {
        let area = rect(0., 0., 100., 100.);
        let holes = [
            rect(10., 10., 30., 30.),
            rect(30., 20., 40., 40.), // overlaps the first
            rect(-5., 90., 20., 50.), // sticks out
            rect(200., 0., 5., 5.),   // elsewhere
        ];
        let out = outside(area, &holes);
        for y in 0..100 {
            for x in 0..100 {
                let p = pt(x as f32 + 0.5, y as f32 + 0.5);
                let lit = holes.iter().any(|h| h.contains(p));
                let n = out.iter().filter(|r| r.contains(p)).count();
                assert_eq!(n, usize::from(!lit), "{p:?}");
            }
        }
        assert_eq!(outside(area, &[]), vec![area]);
        assert!(outside(area, &[area]).is_empty());
    }

    #[test]
    fn a_square_frame_has_sharp_corners_and_a_hole() {
        let r = rect(10., 10., 100., 60.);
        let style = Style {
            square: true,
            ..filled(Fill::Half)
        };
        let s = Shape {
            size: 4.,
            style,
            ..shape(Tool::Rect, Form::Box(r))
        };
        let [Op::Tint(inside, _), Op::Fill(line, _)] = &s.ops()[..] else {
            panic!("{:?}", s.ops());
        };
        assert_eq!(inside[0], Seg::Move(pt(10., 10.)));
        assert_eq!(line[0], Seg::Move(pt(8., 8.)));
        assert_eq!((line.len(), line[5]), (10, Seg::Move(pt(12., 12.))));
        // Too thick for a hole.
        assert_eq!(frame(rect(0., 0., 5., 50.), 6.).len(), 5);
    }

    #[test]
    fn text_goes_with_what_covers_it() {
        let r = rect(0., 0., 10., 10.);
        let mut doc = Doc::new(100., 100.);
        for (tool, fill) in [
            (Tool::Rect, Fill::None),
            (Tool::Rect, Fill::Half),
            // What only a rectangle uses is remembered with every shape.
            (Tool::Oval, Fill::Full),
        ] {
            let style = filled(fill);
            doc.shapes.push(Shape {
                style,
                ..shape(tool, Form::Box(r))
            });
        }
        assert!(doc.hidden().is_empty());
        doc.shapes.push(Shape {
            style: filled(Fill::Full),
            ..shape(Tool::Rect, Form::Box(r))
        });
        doc.shapes
            .push(shape(Tool::Blur, Form::Box(r.shift(50., 0.))));
        assert_eq!(doc.hidden(), [r.shift(50., 0.), r]);
    }

    #[test]
    fn a_label_is_as_wide_as_its_text() {
        let a = text_box(pt(0., 0.), "표지", 3., None);
        let b = text_box(pt(0., 0.), "표지가 늦게 뜸", 3., None);
        assert!(b.w > a.w * 1.8 && a.w > text_size(3.) * 2., "{a:?} {b:?}");
        assert_eq!(a.h, b.h);
    }

    #[test]
    fn a_narrower_label_has_more_lines() {
        let text = "표지가 늦게 뜸 https://example.com/very/long/path";
        let f = text_size(3.);
        for wide in [60., 90., 140., 1000.] {
            let lines = wrap(text, f, Some(wide));
            assert!(lines.iter().all(|l| text_width(l, f) <= wide - f + 0.5));
            let whole: String = lines.concat().split(' ').collect();
            assert_eq!(whole, text.replace(' ', ""), "nothing is lost at {wide}");
        }
        assert_eq!(wrap(text, f, Some(1000.)), [text]);

        let s = shape(Tool::Text, Form::Text(pt(50., 0.), text.into()));
        let (r, all) = (s.bounds(), s.handles());
        assert_eq!(all.len(), 2, "a box has no tail");
        let left = s.stretched(0, pt(r.right() - 120., 0.));
        assert_eq!(left.bounds().right(), r.right());
        assert!(left.bounds().w == 120. && left.bounds().h > r.h);
        let again = left.stretched(1, pt(5000., 0.));
        assert_eq!((again.wide, again.bounds().h), (None, r.h));
    }

    #[test]
    fn a_bubble_points_where_its_tail_is_put() {
        let style = Style {
            label: Label::Bubble,
            ..Style::default()
        };
        let s = Shape {
            style,
            ..shape(Tool::Text, Form::Text(pt(100., 100.), "여기 확인".into()))
        };
        let (r, near) = (s.bounds(), s.handles()[2]);
        assert!(near.y > r.bottom() && near.y < r.bottom() + r.h);
        for tip in [pt(20., 90.), pt(130., 20.), pt(400., 110.), pt(300., 300.)] {
            let s = s.stretched(2, tip);
            let Op::Fill(tail, _) = &s.ops()[1] else {
                panic!("no tail to {tip:?}");
            };
            assert!(matches!(tail[1], Seg::Quad(end, _) if end == tip));
            assert_eq!(s.moved(5., 5.).handles()[2], pt(tip.x + 5., tip.y + 5.));
        }
        let into = s.stretched(2, r.center());
        assert_eq!(into.ops().len(), 2, "a tail put into the box is gone");
    }

    #[test]
    fn a_number_points_only_when_it_has_an_arrow() {
        let at = pt(100., 100.);
        let bare = shape(Tool::Number, Form::Number(at, 1));
        assert_eq!((bare.ops().len(), bare.handles().len()), (2, 0));
        let style = Style {
            arrow: true,
            ..Style::default()
        };
        let s = Shape { style, ..bare };
        assert!(s.handles()[0].x > s.bounds().right());

        let tip = pt(40., 160.);
        let s = s.stretched(0, tip);
        let Op::Fill(arrow, _) = &s.ops()[0] else {
            panic!("no arrow");
        };
        let near = |seg: &Seg| matches!(seg, Seg::Line(p) if p.dist(tip) < 0.01);
        assert!(arrow.iter().any(near) && s.hit(pt(70., 130.), 7.));
        assert_eq!(s.moved(5., 5.).handles(), [pt(45., 165.)]);
        let into = s.stretched(0, pt(102., 100.));
        assert_eq!(into.ops().len(), 2, "an arrow put into the circle is gone");
    }
}
