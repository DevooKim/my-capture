//! Work on the captured pixels themselves: highlighter, blur, measuring.

use crate::bitmap::{Bitmap, Pix};

/// The highlighter: multiplied onto light paper, screened onto dark, so the
/// text keeps its color.
pub fn dye(p: Pix, color: u32) -> Bitmap {
    let sum: u64 = p
        .data
        .chunks_exact(4)
        .map(|c| c[0] as u64 + c[1] as u64 + c[2] as u64)
        .sum();
    let dark = sum < 330 * (p.data.len() as u64 / 4).max(1);
    let [_, r, g, b] = color.to_be_bytes();
    let table = [b, g, r].map(|c| {
        let mut to = [0u8; 256];
        for (v, to) in to.iter_mut().enumerate() {
            let (v, c) = (v as f32, c as f32);
            let (mixed, part) = if dark {
                (255. - (255. - v) * (255. - c) / 255., 0.45)
            } else {
                (v * c / 255., 0.7)
            };
            *to = (v + (mixed - v) * part).round() as u8;
        }
        to
    });
    let mut data = p.data.to_vec();
    for px in data.chunks_exact_mut(4) {
        for (v, to) in px.iter_mut().zip(&table) {
            *v = to[*v as usize];
        }
    }
    Bitmap {
        w: p.w,
        h: p.h,
        data,
    }
}

/// A blur that cannot be undone. A plain one lets someone guess the text back
/// by trying letters, so every place is made of a few pixels picked at random
/// around it. `cell` is about how far a pixel spreads.
pub fn blur(p: Pix, cell: f32, seed: u32) -> Bitmap {
    const PICKS: usize = 12;
    if p.w == 0 || p.h == 0 {
        return Bitmap::default();
    }
    let cells = |n: u32| ((n as f32 / cell).round() as u32).clamp(1, n) as usize;
    let (cols, rows) = (cells(p.w), cells(p.h));
    let (cw, ch) = (p.w as f32 / cols as f32, p.h as f32 / rows as f32);
    let mut random = seed as u64 | 1 << 40;
    // From the cell and half of each one next to it.
    let mut near = |n: usize, size: f32, end: u32| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        let part = (random >> 24 & 0xffff) as f32 / 65535.;
        (((n as f32 - 0.5 + 2. * part) * size).max(0.) as u32).min(end - 1)
    };
    let mut small = vec![[0f32; 3]; cols * rows];
    for (i, c) in small.iter_mut().enumerate() {
        for _ in 0..PICKS {
            let from = p.at(near(i % cols, cw, p.w), near(i / cols, ch, p.h));
            for (c, v) in c.iter_mut().zip(from) {
                *c += v as f32 / PICKS as f32;
            }
        }
    }
    for (step, len) in [(1, cols), (cols, rows), (1, cols), (cols, rows)] {
        let from = small.clone();
        for (i, c) in small.iter_mut().enumerate() {
            let n = i / step % len;
            let a = from[if n > 0 { i - step } else { i }];
            let b = from[if n + 1 < len { i + step } else { i }];
            *c = std::array::from_fn(|k| (a[k] + 2. * c[k] + b[k]) / 4.);
        }
    }
    // Back to full size, between the middles of the cells.
    let place = |v: u32, size: f32, n: usize| {
        let at = ((v as f32 + 0.5) / size - 0.5).clamp(0., (n - 1) as f32);
        (at as usize, (at as usize + 1).min(n - 1), at.fract())
    };
    let mix = |a: [f32; 3], b: [f32; 3], part: f32| -> [f32; 3] {
        std::array::from_fn(|k| a[k] + (b[k] - a[k]) * part)
    };
    let across: Vec<_> = (0..p.w).map(|x| place(x, cw, cols)).collect();
    let mut line = vec![[0f32; 3]; cols];
    let mut data = Vec::with_capacity(p.data.len());
    for y in 0..p.h {
        let (top, low, part) = place(y, ch, rows);
        for (i, c) in line.iter_mut().enumerate() {
            *c = mix(small[top * cols + i], small[low * cols + i], part);
        }
        for &(l, r, part) in &across {
            let [b, g, r] = mix(line[l], line[r], part).map(|v| (v + 0.5) as u8);
            data.extend([b, g, r, 255]);
        }
    }
    Bitmap {
        w: p.w,
        h: p.h,
        data,
    }
}

/// How far the color under a pixel runs in each direction, as pixel edges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    pub left: u32,
    pub right: u32,
    pub top: u32,
    pub bottom: u32,
}

pub fn reach(p: Pix, x: u32, y: u32) -> Reach {
    let from = p.at(x, y);
    let same = |x: u32, y: u32| {
        let c = p.at(x, y);
        (0..3)
            .map(|i| (c[i] as i32 - from[i] as i32).abs())
            .sum::<i32>()
            < 30
    };
    let mut r = Reach {
        left: x,
        right: x + 1,
        top: y,
        bottom: y + 1,
    };
    while r.left > 0 && same(r.left - 1, y) {
        r.left -= 1;
    }
    while r.right < p.w && same(r.right, y) {
        r.right += 1;
    }
    while r.top > 0 && same(x, r.top - 1) {
        r.top -= 1;
    }
    while r.bottom < p.h && same(x, r.bottom) {
        r.bottom += 1;
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32, at: impl Fn(u32, u32) -> u32) -> Bitmap {
        let mut data = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let [_, r, g, b] = at(x, y).to_be_bytes();
                data.extend([b, g, r, 255]);
            }
        }
        Bitmap { w, h, data }
    }

    #[test]
    fn highlighter_keeps_text_dark_on_light_and_light_on_dark() {
        let page = picture(10, 4, |x, _| if x == 5 { 0x000000 } else { 0xffffff });
        let on = dye(page.pix(), 0xffc53d);
        assert_eq!(on.pix().at(5, 1), [0, 0, 0, 255]);
        let [b, _, r, _] = on.pix().at(1, 1);
        assert!(r == 255 && b < 140, "paper turns yellow: r {r} b {b}");
        let night = picture(10, 4, |x, _| if x == 5 { 0xffffff } else { 0x101010 });
        let on = dye(night.pix(), 0xffc53d);
        assert_eq!(on.pix().at(5, 1), [255, 255, 255, 255]);
        assert!(on.pix().at(1, 1)[2] > 100);
    }

    #[test]
    fn blur_hides_text_and_repeats_with_the_same_seed() {
        // Dark strokes on a page, about as dense as text.
        let page = picture(160, 40, |x, y| {
            if x / 3 % 3 == 0 && y / 2 % 4 != 3 {
                0x101010
            } else {
                0xf4f1ea
            }
        });
        let contrast = |p: Pix| {
            let light = || p.data.chunks_exact(4).map(|c| c[0]);
            light().max().unwrap() - light().min().unwrap()
        };
        let a = blur(page.pix(), 10., 7);
        assert_eq!((a.w, a.h), (160, 40));
        assert!(contrast(page.pix()) > 200 && contrast(a.pix()) < 70);
        assert!(a.data == blur(page.pix(), 10., 7).data);
        assert!(a.data != blur(page.pix(), 10., 8).data);
        let flat = picture(50, 20, |_, _| 0x336699);
        assert!(blur(flat.pix(), 10., 1).data == flat.data);
    }

    #[test]
    fn blur_takes_areas_smaller_than_a_cell() {
        for (w, h) in [(1, 1), (3, 2), (1, 50)] {
            let p = picture(w, h, |_, _| 0x336699);
            assert!(blur(p.pix(), 14., 1).data == p.data);
        }
        assert!(blur(Bitmap::default().pix(), 14., 1).data.is_empty());
    }

    #[test]
    fn reach_stops_at_edges_and_at_the_border() {
        let p = picture(40, 30, |x, y| {
            if (10..30).contains(&x) && (5..25).contains(&y) {
                0xffffff
            } else {
                0x222222
            }
        });
        assert_eq!(
            reach(p.pix(), 15, 12),
            Reach {
                left: 10,
                right: 30,
                top: 5,
                bottom: 25
            }
        );
        assert_eq!(
            reach(p.pix(), 0, 0),
            Reach {
                left: 0,
                right: 40,
                top: 0,
                bottom: 30
            }
        );
    }
}
