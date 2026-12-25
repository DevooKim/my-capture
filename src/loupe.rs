//! The magnifier next to the pointer.

use gpui::{px, Window};
use mccore::bitmap::{Bitmap, Pix};
use mccore::geom::{rect, Pt, Rect};

use crate::app::area;
use crate::frame::ring;
use crate::picture::Picture;
use crate::theme::*;

const SIDE: f32 = 120.;
/// Pixels across; the one under the pointer is in the middle.
const N: usize = 15;

/// Beside the pointer, with room for a label under it, never over the pointer.
pub fn place(at: Pt, screen: Rect) -> Rect {
    let x = if at.x + 142. > screen.right() {
        at.x - 142.
    } else {
        at.x + 22.
    };
    let y = if at.y + 174. > screen.bottom() {
        at.y - 174.
    } else {
        at.y + 22.
    };
    rect(x, y, SIDE, SIDE)
}

/// The pixels around `x`, `y`, large enough to tell them apart.
pub fn magnify(p: Pix, (x, y): (i32, i32)) -> Picture {
    let side = SIDE as usize * 2;
    let cell = side / N;
    let half = N as i32 / 2;
    let mut data = Vec::with_capacity(side * side * 4);
    for j in y - half..=y + half {
        let mut row = Vec::with_capacity(side * 4);
        for i in x - half..=x + half {
            let inside = i >= 0 && j >= 0 && i < p.w as i32 && j < p.h as i32;
            let px = if inside {
                p.at(i as u32, j as u32)
            } else {
                [13, 13, 13, 255]
            };
            row.extend(std::iter::repeat_n(px, cell).flatten());
        }
        for _ in 0..cell {
            data.extend_from_slice(&row);
        }
    }
    Picture::new(Bitmap {
        w: side as u32,
        h: side as u32,
        data,
    })
}

pub fn paint(glass: &Picture, to: Rect, window: &mut Window) {
    glass.paint(area(to), px(10.), window);
    // Two rings: one of them shows on white, the other on black.
    ring(to, 10., 0.5, 1., alpha(0, 0.35), window);
    ring(to, 10., -0.5, 1., alpha(0xffffff, 0.4), window);
    let step = SIDE / N as f32;
    let mid = (N / 2) as f32 * step;
    let mid = rect(to.x + mid, to.y + mid, step, step);
    ring(mid, 0., 1.5, 1., alpha(0, 0.7), window);
    ring(mid, 0., 0.5, 1., alpha(0xffffff, 1.), window);
}
