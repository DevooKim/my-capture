//! Turns screen pictures into a GIF that loops forever. Every frame has its own
//! palette and is not dithered: on recordings of apps that was smaller and
//! nearer to the source than one shared palette or dithering.

use std::io::Write;

use crate::bitmap::Pix;

/// Video compression moves a still pixel by this much; it counts as unchanged.
const STILL: u8 = 4;
/// A pixel this near to the colour on its left takes that colour.
const RUN: u8 = 2;
/// Colours this near to each other share one palette entry.
const ALIKE: u8 = 4;
/// Palette entries for colours; one more stands for "unchanged".
const COLORS: usize = 255;

/// Writes a GIF frame by frame. Holds one picture, never the whole recording.
pub struct Encoder<W: Write> {
    out: gif::Encoder<W>,
    w: u32,
    h: u32,
    /// The source pixels that are on screen now, each from when it last changed.
    seen: Vec<u8>,
    /// The palette colours that stand for them.
    drawn: Vec<[u8; 3]>,
    /// The last frame, until it is known how long it stays, in 1/100 s.
    last: Option<(gif::Frame<'static>, u32)>,
}

impl<W: Write> Encoder<W> {
    /// Starts a GIF of this size.
    pub fn new(out: W, w: u32, h: u32) -> Result<Self, String> {
        let side = |n: u32| u16::try_from(n).ok().filter(|n| *n > 0);
        let (Some(gw), Some(gh)) = (side(w), side(h)) else {
            return Err(format!("no GIF can be {w} x {h}"));
        };
        let mut out = gif::Encoder::new(out, gw, gh, &[]).map_err(|e| e.to_string())?;
        out.set_repeat(gif::Repeat::Infinite)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            out,
            w,
            h,
            seen: Vec::new(),
            drawn: Vec::new(),
            last: None,
        })
    }

    /// Takes `p` as already on screen, without writing it.
    pub fn assume(&mut self, p: Pix) {
        self.seen = p.data.to_vec();
        self.drawn = p.data.chunks_exact(4).map(|c| [c[0], c[1], c[2]]).collect();
    }

    /// Adds a picture that stays for `cs` hundredths of a second. One that looks
    /// like the last only makes that one stay longer.
    pub fn frame(&mut self, p: Pix, cs: u32) -> Result<(), String> {
        if (p.w, p.h) != (self.w, self.h) {
            return Err("frame has another size than the GIF".into());
        }
        let fresh = self.seen.is_empty();
        if fresh {
            self.assume(p);
        }
        let width = self.w as usize;
        let moved = |new: &[u8], old: &[u8]| fresh || !near(new, old, STILL);
        let mut colors = Colors::new();
        let (mut left, mut right, mut top, mut bottom) = (width, 0, 0, 0);
        for y in 0..self.h as usize {
            let row = p.row(y as u32);
            let old = &self.seen[y * width * 4..][..width * 4];
            if !fresh && row == old {
                continue;
            }
            for (x, (new, old)) in row.chunks_exact(4).zip(old.chunks_exact(4)).enumerate() {
                if moved(new, old) {
                    if right == 0 {
                        top = y;
                    }
                    (left, right, bottom) = (left.min(x), right.max(x + 1), y + 1);
                    colors.add(new);
                }
            }
        }
        if right == 0 {
            if let Some((_, stay)) = &mut self.last {
                *stay += cs;
            }
            return Ok(());
        }

        let palette = colors.palette();
        let clear = palette.len() as u8;
        let mut nearest = Nearest::new(&palette);
        let mut indices = Vec::with_capacity((right - left) * (bottom - top));
        for y in top..bottom {
            let mut before = clear;
            for at in y * width + left..y * width + right {
                let new = &p.data[at * 4..][..4];
                let old = &mut self.seen[at * 4..][..4];
                let beside = palette.get(before as usize);
                before = if moved(new, old) {
                    old.copy_from_slice(new);
                    let i = match beside {
                        Some(c) if near(c, new, RUN) => before,
                        _ => nearest.index(new),
                    };
                    self.drawn[at] = palette[i as usize];
                    i
                } else if beside == Some(&self.drawn[at]) {
                    // Looks the same as leaving it, and long runs pack better.
                    before
                } else {
                    clear
                };
                indices.push(before);
            }
        }

        let mut frame = gif::Frame {
            left: left as u16,
            top: top as u16,
            width: (right - left) as u16,
            height: (bottom - top) as u16,
            transparent: Some(clear),
            palette: Some(
                palette
                    .iter()
                    .flat_map(|c| [c[2], c[1], c[0]])
                    .chain([0; 3])
                    .collect(),
            ),
            buffer: indices.into(),
            ..Default::default()
        };
        frame.make_lzw_pre_encoded();
        self.flush()?;
        self.last = Some((frame, cs));
        Ok(())
    }

    /// Writes what is left and hands the writer back.
    pub fn finish(mut self) -> Result<W, String> {
        self.flush()?;
        self.out.into_inner().map_err(|e| e.to_string())
    }

    fn flush(&mut self) -> Result<(), String> {
        let Some((mut frame, mut stay)) = self.last.take() else {
            return Ok(());
        };
        loop {
            frame.delay = stay.min(u16::MAX.into()) as u16;
            self.out
                .write_lzw_pre_encoded_frame(&frame)
                .map_err(|e| e.to_string())?;
            stay -= u32::from(frame.delay);
            if stay == 0 {
                return Ok(());
            }
            // No single frame can stay longer; an empty one goes on.
            frame = gif::Frame {
                width: 1,
                height: 1,
                transparent: Some(0),
                palette: Some(vec![0; 6]),
                buffer: vec![0].into(),
                ..Default::default()
            };
            frame.make_lzw_pre_encoded();
        }
    }
}

/// Whether no channel differs by more than `by`.
fn near(a: &[u8], b: &[u8], by: u8) -> bool {
    a[0].abs_diff(b[0]) <= by && a[1].abs_diff(b[1]) <= by && a[2].abs_diff(b[2]) <= by
}

/// Finds the palette entry for a colour, remembering earlier answers.
struct Nearest<'a> {
    palette: &'a [[u8; 3]],
    known: Vec<(u32, u8)>,
}

impl<'a> Nearest<'a> {
    fn new(palette: &'a [[u8; 3]]) -> Self {
        Self {
            palette,
            known: vec![(u32::MAX, 0); 1 << 16],
        }
    }

    fn index(&mut self, c: &[u8]) -> u8 {
        let id = u32::from_le_bytes([c[0], c[1], c[2], 0]);
        let slot = &mut self.known[(id.wrapping_mul(0x9E37_79B1) >> 16) as usize];
        if slot.0 != id {
            let far = |p: &[u8; 3]| -> u32 {
                (0..3).map(|i| u32::from(p[i].abs_diff(c[i])).pow(2)).sum()
            };
            let best = (0..self.palette.len()).min_by_key(|&i| far(&self.palette[i]));
            *slot = (id, best.unwrap_or(0) as u8);
        }
        slot.1
    }
}

/// Counts colours, in cells of 4 x 4 x 4.
struct Colors {
    cells: Vec<Cell>,
    used: Vec<u32>,
}

#[derive(Clone, Copy, Default)]
struct Cell {
    count: u32,
    /// The commonest colour, by majority vote.
    color: [u8; 3],
    votes: u32,
}

impl Colors {
    fn new() -> Self {
        Self {
            cells: vec![Cell::default(); 1 << 18],
            used: Vec::new(),
        }
    }

    fn add(&mut self, c: &[u8]) {
        let i = (c[0] as usize >> 2) << 12 | (c[1] as usize >> 2) << 6 | c[2] as usize >> 2;
        let cell = &mut self.cells[i];
        if cell.count == 0 {
            self.used.push(i as u32);
        }
        cell.count += 1;
        if cell.votes == 0 {
            cell.color = [c[0], c[1], c[2]];
        }
        if cell.color == [c[0], c[1], c[2]] {
            cell.votes += 1;
        } else {
            cell.votes -= 1;
        }
    }

    /// Splits the group with the largest error until the palette is full. A
    /// colour that rules its group is kept exactly, so flat areas stay as they
    /// are in every frame.
    fn palette(self) -> Vec<[u8; 3]> {
        let mut colors: Vec<_> = self
            .used
            .iter()
            .map(|&i| &self.cells[i as usize])
            // The root keeps small, distinct things from being outvoted.
            .map(|c| (c.color, f64::from(c.count).sqrt()))
            .collect();
        let mut groups = vec![Group::new(&colors, 0, colors.len())];
        while groups.len() < COLORS {
            let worst = (0..groups.len())
                .filter(|&i| groups[i].wide)
                .max_by(|&i, &j| groups[i].error.total_cmp(&groups[j].error));
            let Some(worst) = worst else {
                break;
            };
            let g = groups.swap_remove(worst);
            let part = &mut colors[g.from..g.to];
            let mut cut = 0;
            for i in 0..part.len() {
                if f64::from(part[i].0[g.axis]) <= g.mean[g.axis] {
                    part.swap(i, cut);
                    cut += 1;
                }
            }
            groups.push(Group::new(&colors, g.from, g.from + cut));
            groups.push(Group::new(&colors, g.from + cut, g.to));
        }
        groups
            .iter()
            .map(|g| {
                let part = &colors[g.from..g.to];
                part.iter()
                    .find(|c| c.1 * 2. >= g.weight)
                    .map_or(g.mean.map(|m| m.round() as u8), |c| c.0)
            })
            .collect()
    }
}

/// Neighbouring colours that will share a palette entry.
struct Group {
    from: usize,
    to: usize,
    weight: f64,
    mean: [f64; 3],
    error: f64,
    /// The channel that differs most.
    axis: usize,
    wide: bool,
}

impl Group {
    fn new(colors: &[([u8; 3], f64)], from: usize, to: usize) -> Self {
        let (mut weight, mut sum, mut squares) = (0., [0.; 3], [0.; 3]);
        let (mut low, mut high) = ([u8::MAX; 3], [0; 3]);
        for (c, n) in &colors[from..to] {
            weight += n;
            for i in 0..3 {
                let v = f64::from(c[i]);
                sum[i] += v * n;
                squares[i] += v * v * n;
                low[i] = low[i].min(c[i]);
                high[i] = high[i].max(c[i]);
            }
        }
        let mean = sum.map(|s| s / weight);
        let spread: [f64; 3] = std::array::from_fn(|i| squares[i] - sum[i] * mean[i]);
        let axis = (0..3).fold(0, |a, i| if spread[i] > spread[a] { i } else { a });
        Self {
            from,
            to,
            weight,
            mean,
            error: spread.iter().sum(),
            axis,
            wide: high[axis] - low[axis] > ALIKE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitmap::Bitmap;

    fn paint(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Bitmap {
        let data = (0..w * h)
            .flat_map(|i| {
                let [b, g, r] = f(i % w, i / w);
                [b, g, r, 255]
            })
            .collect();
        Bitmap { w, h, data }
    }

    fn encode(frames: &[(&Bitmap, u32)]) -> Vec<u8> {
        let mut e = Encoder::new(Vec::new(), frames[0].0.w, frames[0].0.h).unwrap();
        for (b, cs) in frames {
            e.frame(b.pix(), *cs).unwrap();
        }
        e.finish().unwrap()
    }

    /// What a viewer shows: each frame's picture and delay.
    fn decode(bytes: &[u8], w: u32, h: u32) -> Vec<(Bitmap, u32)> {
        let mut o = gif::DecodeOptions::new();
        o.set_color_output(gif::ColorOutput::RGBA);
        let mut d = o.read_info(bytes).unwrap();
        assert_eq!((d.width() as u32, d.height() as u32), (w, h));
        assert_eq!(d.repeat(), gif::Repeat::Infinite);
        let mut screen = paint(w, h, |_, _| [0; 3]);
        let mut out = Vec::new();
        while let Some(f) = d.read_next_frame().unwrap() {
            for (i, c) in f.buffer.chunks_exact(4).enumerate() {
                let (x, y) = (i as u32 % f.width as u32, i as u32 / f.width as u32);
                let at = (y + f.top as u32) * w + x + f.left as u32;
                if c[3] != 0 {
                    screen.data[at as usize * 4..][..3].copy_from_slice(&[c[2], c[1], c[0]]);
                }
            }
            out.push((screen.clone(), f.delay as u32));
        }
        out
    }

    fn worst(a: &Bitmap, b: &Bitmap) -> u8 {
        let d = a.data.iter().zip(&b.data).map(|(a, b)| a.abs_diff(*b));
        d.max().unwrap()
    }

    #[test]
    fn few_colors_come_back_exactly() {
        let page = |at: u32| {
            paint(90, 40, move |x, y| match (x, y) {
                _ if x >= at && x < at + 9 && y > 3 && y < 20 => [30, 40, 200],
                _ if (x + y) % 11 == 0 => [20, 20, 20],
                _ => [250, 252, 255],
            })
        };
        let frames = [page(0), page(5), page(60)];
        let bytes = encode(&[(&frames[0], 7), (&frames[1], 6), (&frames[2], 7)]);
        let back = decode(&bytes, 90, 40);
        assert_eq!(back.iter().map(|f| f.1).collect::<Vec<_>>(), [7, 6, 7]);
        for (a, b) in frames.iter().zip(&back) {
            assert_eq!(worst(a, &b.0), 0);
        }
    }

    #[test]
    fn many_colors_stay_close_and_flat_ones_exact() {
        let a = paint(300, 200, |x, y| match (x, y) {
            (..100, _) => [255, 255, 255],
            // A small sign among many shades.
            (200..206, 50..56) => [40, 30, 230],
            _ => [(x * 255 / 300) as u8, (y * 255 / 200) as u8, 128],
        });
        let back = &decode(&encode(&[(&a, 5)]), 300, 200)[0].0;
        assert!(worst(&a, back) <= 24, "{}", worst(&a, back));
        assert_eq!(back.pix().at(50, 100), [255; 4]);
        assert_eq!(back.pix().at(203, 53)[..3], [40, 30, 230]);
    }

    #[test]
    fn same_picture_costs_nothing_and_noise_is_still() {
        let a = paint(64, 64, |x, y| [x as u8 * 3, y as u8 * 3, 90]);
        let noisy = paint(64, 64, |x, y| [x as u8 * 3 + 2, y as u8 * 3, 90 - 3]);
        let one = encode(&[(&a, 14)]);
        assert_eq!(encode(&[(&a, 7), (&a, 1), (&noisy, 6)]), one);
        assert_eq!(decode(&one, 64, 64)[0].1, 14);
    }

    #[test]
    fn slow_change_is_not_lost() {
        let shade = |v: u8| paint(8, 8, |_, _| [v; 3]);
        let mut e = Encoder::new(Vec::new(), 8, 8).unwrap();
        for v in 100..200 {
            e.frame(shade(v).pix(), 3).unwrap();
        }
        let back = decode(&e.finish().unwrap(), 8, 8);
        assert_eq!(back.iter().map(|f| f.1).sum::<u32>(), 300);
        assert!(worst(&back.last().unwrap().0, &shade(199)) <= STILL);
    }

    #[test]
    fn very_long_stay() {
        let (a, b) = (
            paint(4, 4, |_, _| [9; 3]),
            paint(4, 4, |x, _| [x as u8 * 60; 3]),
        );
        let back = decode(&encode(&[(&a, 150_000), (&b, 5)]), 4, 4);
        assert_eq!(back.iter().map(|f| f.1).sum::<u32>(), 150_005);
        assert_eq!(worst(&back[1].0, &a), 0);
        assert_eq!(worst(&back.last().unwrap().0, &b), 0);
    }

    #[test]
    fn odd_sizes() {
        assert!(Encoder::new(Vec::new(), 0, 5).is_err());
        assert!(Encoder::new(Vec::new(), 5, 65536).is_err());
        let dot = paint(1, 1, |_, _| [1, 2, 3]);
        assert_eq!(worst(&decode(&encode(&[(&dot, 2)]), 1, 1)[0].0, &dot), 0);
        let mut e = Encoder::new(Vec::new(), 2, 2).unwrap();
        assert!(e.frame(dot.pix(), 2).is_err());
    }
}
