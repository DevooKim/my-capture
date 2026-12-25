//! Drawing over the screen around a picked area: dimmed surroundings, border,
//! crop marks. Used while picking and, in a window that clicks pass through,
//! while recording and scrolling.

use gpui::{
    canvas, div, point, prelude::*, px, quad, App, BorderStyle, Bounds, Context, PathBuilder,
    Pixels, Task, Window, WindowHandle,
};
use mccore::doc::outside;
use mccore::geom::{rect, Rect};
use mccore::mac::screen::Display;

use crate::app::{area, open_pop};
use crate::native;
use crate::theme::*;

/// Darkens everything but `hole`.
pub fn dim(screen: Rect, hole: Option<(Rect, f32)>, a: f32, window: &mut Window) {
    let color = alpha(0, a);
    let holes: Vec<Rect> = hole.iter().map(|(r, _)| *r).collect();
    for r in outside(screen, &holes) {
        window.paint_quad(gpui::fill(area(r), color));
    }
    let Some((r, q)) = hole.filter(|(_, q)| *q > 0.) else {
        return;
    };
    // The four bits between a rounded corner and the square hole.
    for (x, y, dx, dy) in [
        (r.x, r.y, 1., 1.),
        (r.right(), r.y, -1., 1.),
        (r.x, r.bottom(), 1., -1.),
        (r.right(), r.bottom(), -1., -1.),
    ] {
        let mut p = PathBuilder::fill();
        p.move_to(point(px(x), px(y)));
        p.line_to(point(px(x + dx * q), px(y)));
        // A quarter circle's handle is 0.448 of the radius from the corner.
        p.cubic_bezier_to(
            point(px(x), px(y + dy * q)),
            point(px(x + dx * q * 0.448), px(y)),
            point(px(x), px(y + dy * q * 0.448)),
        );
        p.close();
        if let Ok(path) = p.build() {
            window.paint_path(path, color);
        }
    }
}

/// A line of `width` whose middle runs `d` points outside `r`.
pub fn ring(r: Rect, radius: f32, d: f32, width: f32, color: gpui::Hsla, window: &mut Window) {
    let out = d + width / 2.;
    window.paint_quad(quad(
        area(r.grow(out, out)),
        px(if radius > 0. { radius + out } else { 0. }),
        gpui::transparent_black(),
        px(width),
        color,
        BorderStyle::Solid,
    ));
}

/// The block a click would take.
pub fn outline(r: Rect, radius: f32, a: f32, window: &mut Window) {
    window.paint_quad(gpui::fill(area(r), alpha(GUIDE, 0.16 * a)).corner_radii(px(radius)));
    ring(r, radius, 2.5, 1., alpha(0xffffff, 0.6 * a), window);
    ring(r, radius, 1., 2., alpha(GUIDE, a), window);
}

/// Crop marks, only outside the corners so they never cover the content.
/// `grown` runs from 0 to 1.
pub fn marks(r: Rect, color: u32, grown: f32, window: &mut Window) {
    const LINE: f32 = 1.5;
    let (from, len) = (6., 13. * grown);
    if len < 0.5 {
        return;
    }
    let mut bar = |x: f32, y: f32, w: f32, h: f32| {
        window.paint_quad(gpui::fill(area(rect(x, y, w, h)), alpha(color, 1.)));
    };
    for y in [r.y - LINE / 2., r.bottom() - LINE / 2.] {
        bar(r.x - from - len, y, len, LINE);
        bar(r.right() + from, y, len, LINE);
    }
    for x in [r.x - LINE / 2., r.right() - LINE / 2.] {
        bar(x, r.y - from - len, LINE, len);
        bar(x, r.bottom() + from, LINE, len);
    }
}

/// The border of an area being taken. Where it touches the screen's edge it
/// moves inside, so it can be seen.
pub fn border(r: Rect, radius: f32, color: u32, screen: Rect, window: &mut Window) {
    let edge = screen.grow(-0.75, -0.75);
    let r = r.grow(0.75, 0.75).intersect(edge);
    ring(r, radius, 0., 1.5, alpha(color, 1.), window);
}

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    /// Live: the area stays clear, the rest is dimmed.
    Live(u32),
    /// A short flash where a picture was taken.
    Flash,
}

/// A window over a whole display that every click passes through.
pub struct Frame {
    screen: Rect,
    r: Rect,
    radius: f32,
    look: Look,
    /// 1 to 0 while a flash fades.
    left: f32,
    _fade: Option<Task<()>>,
}

pub fn open(
    display: &Display,
    r: Rect,
    radius: f32,
    look: Look,
    cx: &mut App,
) -> Option<WindowHandle<Frame>> {
    let at = display.r;
    open_pop(at, false, cx, move |window, cx| {
        native::cover(window, at, true);
        let fade = (look == Look::Flash).then(|| {
            cx.spawn_in(window, async move |this, cx| {
                const STEPS: u32 = 14;
                for n in (0..STEPS).rev() {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(18))
                        .await;
                    let _ = this.update(cx, |f: &mut Frame, cx| {
                        f.left = (n as f32 / STEPS as f32).powi(2);
                        cx.notify();
                    });
                }
                let _ = cx.update(|window, _| window.remove_window());
            })
        });
        Frame {
            screen: rect(0., 0., at.w, at.h),
            r,
            radius,
            look,
            left: 1.,
            _fade: fade,
        }
    })
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (screen, r, radius, look, left) =
            (self.screen, self.r, self.radius, self.look, self.left);
        div().size_full().child(
            canvas(
                |_, _, _| (),
                move |_: Bounds<Pixels>, _, window, _| match look {
                    Look::Live(color) => {
                        dim(screen, Some((r, radius)), 0.32, window);
                        border(r, radius, color, screen, window);
                        marks(r, color, 1., window);
                    }
                    Look::Flash => window.paint_quad(
                        gpui::fill(area(r), alpha(0xffffff, 0.7 * left)).corner_radii(px(radius)),
                    ),
                },
            )
            .size_full(),
        )
    }
}

/// Where a bar of `size` goes for the area `r`: below it, above it when there
/// is no room, inside when the area fills the screen.
pub fn beside(r: Rect, (w, h): (f32, f32), screen: Rect) -> Rect {
    const GAP: f32 = 24.;
    let mut y = r.bottom() + GAP;
    if y + h > screen.h - 10. {
        y = r.y - GAP - h;
    }
    if y < 34. {
        y = r.bottom().min(screen.h) - h - 20.;
    }
    let x = (r.center().x - w / 2.).clamp(12., (screen.w - w - 12.).max(12.));
    rect(x.round(), y.round(), w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_stays_on_the_screen_and_off_the_area() {
        let screen = rect(0., 0., 1440., 900.);
        let bar = (300., 44.);
        let below = beside(rect(500., 200., 400., 300.), bar, screen);
        assert_eq!((below.x, below.y), (550., 524.));
        let above = beside(rect(500., 500., 400., 380.), bar, screen);
        assert_eq!(above.bottom(), 476.);
        let inside = beside(screen, bar, screen);
        assert!(screen.covers(inside, 0.));
        let corner = beside(rect(1400., 10., 30., 30.), bar, screen);
        assert!(screen.covers(corner, 0.) && corner.y > 40.);
    }
}
