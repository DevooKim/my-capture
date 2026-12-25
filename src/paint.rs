//! Annotations on the screen: the same `Op`s the export draws, painted by
//! GPUI at the editor's zoom.

use gpui::{
    point, px, App, Bounds, Font, FontWeight, PathBuilder, PathStyle, Pixels, Point, SharedString,
    StrokeOptions, TextRun, Window,
};
use lyon::path::{LineCap, LineJoin};
use mccore::doc::{outside, round_rect, Op, Seg, SPOT, TINT};
use mccore::geom::{pt, rect, Pt, Rect};

use crate::app::area;
use crate::theme::*;

/// Where the picture's own coordinates are in the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Map {
    /// The window place of the picture's 0, 0.
    pub origin: Pt,
    pub zoom: f32,
    /// Device pixels per point.
    pub scale: f32,
}

impl Map {
    pub fn pt(&self, p: Pt) -> Pt {
        pt(
            self.origin.x + p.x * self.zoom,
            self.origin.y + p.y * self.zoom,
        )
    }

    /// Whole device pixels, so neighbouring rectangles meet without a seam.
    pub fn rect(&self, r: Rect) -> Rect {
        let snap = |v: f32| (v * self.scale).round() / self.scale;
        let (a, b) = (self.pt(r.origin()), self.pt(pt(r.right(), r.bottom())));
        let (x, y) = (snap(a.x), snap(a.y));
        rect(x, y, snap(b.x) - x, snap(b.y) - y)
    }

    pub fn back(&self, p: Pt) -> Pt {
        pt(
            (p.x - self.origin.x) / self.zoom,
            (p.y - self.origin.y) / self.zoom,
        )
    }

    fn at(&self, p: Pt) -> Point<Pixels> {
        let p = self.pt(p);
        point(px(p.x), px(p.y))
    }
}

fn trace(map: &Map, segs: &[Seg], p: &mut PathBuilder) {
    for s in segs {
        match *s {
            Seg::Move(a) => p.move_to(map.at(a)),
            Seg::Line(a) => p.line_to(map.at(a)),
            Seg::Quad(a, c) => p.curve_to(map.at(a), map.at(c)),
            Seg::Cubic(a, c, d) => p.cubic_bezier_to(map.at(a), map.at(c), map.at(d)),
            Seg::Close => p.close(),
        }
    }
}

fn font() -> Font {
    Font {
        weight: FontWeight::SEMIBOLD,
        ..gpui::font(FONT)
    }
}

/// `a` fades a preview.
pub fn op(map: &Map, op: &Op, a: f32, window: &mut Window, cx: &mut App) {
    match op {
        Op::Fill(segs, color) | Op::Tint(segs, color) => {
            let part = if matches!(op, Op::Tint(..)) { TINT } else { 1. };
            let mut p = PathBuilder::fill();
            trace(map, segs, &mut p);
            if let Ok(path) = p.build() {
                window.paint_path(path, alpha(*color, a * part));
            }
        }
        Op::Stroke(segs, width, color) => {
            let options = StrokeOptions::default()
                .with_line_width(width * map.zoom)
                .with_line_cap(LineCap::Round)
                .with_line_join(LineJoin::Round);
            let mut p = PathBuilder::default().with_style(PathStyle::Stroke(options));
            trace(map, segs, &mut p);
            if let Ok(path) = p.build() {
                window.paint_path(path, alpha(*color, a));
            }
        }
        Op::Text {
            at,
            center,
            size,
            text,
            color,
        } => {
            let run = TextRun {
                len: text.len(),
                font: font(),
                color: alpha(*color, a),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let size = px(size * map.zoom);
            let line = window.text_system().shape_line(
                SharedString::from(text.clone()),
                size,
                &[run],
                None,
            );
            let height = size * 1.3;
            let mut to = map.at(*at);
            to.y -= height / 2.;
            if *center {
                to.x -= line.width / 2.;
            }
            let _ = line.paint(to, height, window, cx);
        }
    }
}

/// Darkens the picture around the spotlights. `radius` is the picture's own.
pub fn spotlight(map: &Map, crop: Rect, radius: f32, holes: &[Rect], a: f32, window: &mut Window) {
    let holes: Vec<Rect> = holes
        .iter()
        .map(|h| h.intersect(crop))
        .filter(|h| !h.is_empty())
        .collect();
    let meet = holes
        .iter()
        .enumerate()
        .any(|(i, h)| holes[..i].iter().any(|o| !o.intersect(*h).is_empty()));
    if meet {
        // One path cannot say "outside both"; square corners can be tiled.
        let holes: Vec<Rect> = holes.iter().map(|h| map.rect(*h)).collect();
        for r in outside(map.rect(crop), &holes) {
            window.paint_quad(gpui::fill(area(r), alpha(0, a)));
        }
        return;
    }
    let mut p = PathBuilder::fill();
    trace(map, &round_rect(crop, radius), &mut p);
    for h in &holes {
        trace(map, &round_rect(*h, SPOT), &mut p);
    }
    if let Ok(path) = p.build() {
        window.paint_path(path, alpha(0, a));
    }
}

/// A dot to drag a shape by.
pub fn handle(at: Pt, window: &mut Window) {
    let r = rect(at.x - 6., at.y - 6., 12., 12.);
    let ring = gpui::quad(
        area(r),
        px(6.),
        c(0xffffff),
        px(2.),
        c(GUIDE),
        gpui::BorderStyle::Solid,
    );
    window.paint_quad(ring);
}

pub fn from(b: Bounds<Pixels>) -> Rect {
    rect(
        b.origin.x.into(),
        b.origin.y.into(),
        b.size.width.into(),
        b.size.height.into(),
    )
}
