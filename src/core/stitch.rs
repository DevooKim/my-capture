//! Joins successive pictures of one scrolling area into a single tall picture.
//!
//! Every row is reduced to a short line of numbers that says how brightness
//! changes from left to right. A new frame is placed where its rows agree with
//! the rows joined so far, and only when no other place explains it as well.

use crate::bitmap::{Bitmap, Pix};

/// Numbers per row: a multiple of 16, for the vector instructions.
const CELLS: usize = 96;
/// Right edge left out of matching, where an overlay scroll bar lives.
const BAR: usize = 32;
/// Difference in brightness that still counts as equal.
const SLACK: u8 = 4;
/// Vertical change that makes a cell worth something as evidence.
const DETAIL: u8 = 8;
/// Evidence a place needs, in cells: about one short line of text.
const ENOUGH: u32 = 240;
/// Cells by which any other place has to be worse.
const CLEAR: u32 = 16;
/// Cells that may differ in a place still called a perfect match.
const NOISE: u32 = 8;
/// Most a row of a fixed header or footer can cost, so that one that appears
/// or restyles itself on the way does not hide a good match below it.
const FIXED_CAP: u8 = 4;
/// Rows looked at together to see where a frame differs.
const BAND: usize = 24;
/// Rows that share one mark.
const MARK_ROWS: usize = 12;
/// Distance searched in one go beyond a page from the last place.
const FAR_ROWS: i64 = 4000;
/// Places that look right but have an equal, after which the search ends: the
/// content is alike all over.
const DOUBTS: u32 = 16;
/// Cost of something ruled out.
const NEVER: u32 = u32::MAX / 2;

/// What a pushed frame did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// Nothing moved.
    Same,
    /// Rows added at the bottom.
    Grew(u32),
    /// Moved back up or to a place already in the picture; nothing added.
    Back,
    /// Does not line up with what we have (scrolled too far, or the content was
    /// replaced). Nothing added; a later frame may line up again.
    Lost,
}

/// One row: its cells, and the range a slightly moved copy of it stays in.
#[derive(Clone, Copy)]
struct Row {
    cell: [u8; CELLS],
    lo: [u8; CELLS],
    hi: [u8; CELLS],
}

impl Row {
    /// Cells that differ by more than a re-rasterized row would.
    fn misses(&self, o: &Row) -> u32 {
        let mut n = 0u8;
        for i in 0..CELLS {
            let (a, b) = (self.cell[i], o.cell[i]);
            n += ((a < o.lo[i]) | (a > o.hi[i]) | (b < self.lo[i]) | (b > self.hi[i])) as u8;
        }
        n as u32
    }

    /// Cells that differ at all, for rows drawn at whole pixels.
    fn differs(&self, o: &Row) -> u32 {
        let pairs = self.cell.iter().zip(&o.cell);
        pairs
            .map(|(a, b)| (a.abs_diff(*b) > SLACK) as u8)
            .sum::<u8>() as u32
    }

    /// Cells on the edge of something from top to bottom, and how many of those
    /// are the same in the other row. Moving by part of a pixel changes most.
    fn edges(&self, o: &Row) -> (u32, u32) {
        let (mut all, mut same) = (0u8, 0u8);
        for i in 0..CELLS {
            let edge = self.hi[i].saturating_sub(self.lo[i]) >= 64;
            all += edge as u8;
            same += (edge & (self.cell[i].abs_diff(o.cell[i]) <= 2)) as u8;
        }
        (all as u32, same as u32)
    }

    /// Sum of differences, each limited so that changed parts do not dominate.
    fn distance(&self, o: &Row) -> u32 {
        let pairs = self.cell.iter().zip(&o.cell);
        pairs
            .map(|(a, b)| a.abs_diff(*b).min(24) as u16)
            .sum::<u16>() as u32
    }
}

/// How strictly to tell a right place from one that looks like it.
struct Measure {
    /// Cells in which two rows differ.
    count: fn(&Row, &Row) -> u32,
    /// One cell in this many may differ wherever there is detail.
    stray: u32,
    /// How many times worse any other place has to be.
    clear: u32,
    /// Whether alike places still have to be told apart by how close they come.
    blurry: bool,
}

/// For content drawn at whole pixels: what is the same is the same to the digit.
const EXACT: Measure = Measure {
    count: Row::differs,
    stray: u32::MAX,
    clear: 3,
    blurry: false,
};

/// For content drawn again a part of a pixel further.
const REDRAWN: Measure = Measure {
    count: Row::misses,
    stray: 12,
    clear: 5,
    blurry: true,
};

/// A frame reduced to rows.
struct Frame {
    rows: Vec<Row>,
    /// Evidence in the rows above each row.
    detail: Vec<u32>,
    /// Cost of taking each row as fixed on the screen.
    fixed: Vec<u8>,
    /// The richest row of each short stretch, where it has any detail.
    marks: Vec<usize>,
}

impl Frame {
    fn detail(&self, from: usize, to: usize) -> u32 {
        self.detail[to] - self.detail[from]
    }
}

/// A place for a frame, and which of its rows moved with the page.
#[derive(Clone, Copy)]
struct Fit {
    at: i64,
    cost: u32,
    top: usize,
    end: usize,
}

/// Collects frames into one tall picture.
pub struct Stitcher {
    out: Bitmap,
    rows: Vec<Row>,
    /// Rows of the last frame that lined up.
    last: Vec<Row>,
    /// Where that frame's first row sits in the picture; negative above it.
    at: i64,
    /// Rows of that frame that show the same thing as the picture.
    shared: (usize, usize),
    /// How far from there the frames since then were searched for in vain.
    sought: i64,
}

impl Stitcher {
    /// Starts with the first picture of the area.
    pub fn new(first: Bitmap) -> Self {
        let rows = scan(first.pix());
        Self {
            last: rows.clone(),
            shared: (0, rows.len()),
            sought: 0,
            at: 0,
            rows,
            out: first,
        }
    }

    /// Adds what is new in the next picture of the same area.
    pub fn push(&mut self, frame: Pix) -> Step {
        let h = self.last.len();
        if frame.w != self.out.w || frame.h as usize != h {
            return Step::Lost;
        }
        let rows = scan(frame);
        if rows.iter().zip(&self.last).all(|(a, b)| a.cell == b.cell) {
            self.clean_edge(frame, self.at, self.shared);
            return Step::Same;
        }
        let detail = detail(&rows);
        let pairs = rows.iter().zip(&self.last);
        let new = Frame {
            fixed: pairs
                .map(|(a, b)| (a.misses(b) as u8).min(FIXED_CAP))
                .collect(),
            marks: (0..h)
                .step_by(MARK_ROWS)
                .filter_map(|y| {
                    (y..h.min(y + MARK_ROWS))
                        .max_by_key(|&y| detail[y + 1] - detail[y])
                        .filter(|&y| detail[y + 1] > detail[y])
                })
                .collect(),
            detail,
            rows,
        };
        // Around the last place first. The rest of a tall picture is searched a
        // part at a time, one for each frame that is lost.
        let h = h as i64;
        let near = self.locate(&new, 0, h);
        let Some(fit) = near.or_else(|| {
            let from = self.sought.max(h) + 1;
            self.sought = from + FAR_ROWS;
            let fit = self.locate(&new, from, self.sought);
            if self.sought > h + self.rows.len() as i64 {
                self.sought = 0;
            }
            fit
        }) else {
            return Step::Lost;
        };
        self.sought = 0;

        let moved = fit.at != self.at;
        let grown = (fit.at + h - self.rows.len() as i64).max(0) as usize;
        self.at = fit.at;
        self.shared = (fit.top, fit.end);
        self.clean_edge(frame, fit.at, self.shared);
        if grown > 0 {
            self.append(frame, &new, fit);
            self.shared.1 = h as usize;
        }
        self.last = new.rows;
        match (grown, moved) {
            (0, false) => Step::Same,
            (0, true) => Step::Back,
            _ => Step::Grew(grown as u32),
        }
    }

    /// Height of the joined picture so far, in pixels.
    pub fn height(&self) -> u32 {
        self.out.h
    }

    /// The joined picture scaled down to `width` pixels wide, the last `max_h`
    /// rows of it at most. Its cost does not depend on how tall the
    /// picture is.
    pub fn preview(&self, width: u32, max_h: u32) -> Bitmap {
        let (sw, sh) = (self.out.w as usize, self.out.h as usize);
        let w = (width as usize).min(sw);
        if w == 0 || sh == 0 {
            return Bitmap::default();
        }
        let full = (sh * w / sw).max(1);
        let h = full.min(max_h as usize);
        // Up to four samples a side for each pixel, spread over its source box.
        let taps = sw.div_ceil(w).min(4);
        let spread = |i: usize, n: usize, size: usize| (2 * i + 1) * size / (2 * n * taps);
        let columns: Vec<usize> = (0..w * taps).map(|i| spread(i, w, sw) * 4).collect();
        let mut data = Vec::with_capacity(w * h * 4);
        let mut sums = vec![[0u32; 4]; w];
        for y in full - h..full {
            sums.fill([0; 4]);
            for t in 0..taps {
                let row = self.out.pix().row(spread(y * taps + t, full, sh) as u32);
                for (sum, xs) in sums.iter_mut().zip(columns.chunks_exact(taps)) {
                    for &x in xs {
                        for (s, v) in sum.iter_mut().zip(&row[x..x + 4]) {
                            *s += *v as u32;
                        }
                    }
                }
            }
            let n = (taps * taps) as u32;
            data.extend(sums.iter().flatten().map(|s| ((s + n / 2) / n) as u8));
        }
        Bitmap {
            w: w as u32,
            h: h as u32,
            data,
        }
    }

    /// The joined picture.
    pub fn finish(self) -> Bitmap {
        self.out
    }

    /// The row of the picture under row `y` of a frame placed at `at`.
    fn under(&self, at: i64, y: usize) -> &Row {
        &self.rows[(at + y as i64) as usize]
    }

    /// How much row `y` of a frame placed at `at` differs from the picture.
    fn misses(&self, new: &Frame, at: i64, y: usize) -> u32 {
        new.rows[y].misses(self.under(at, y))
    }

    /// Rows of a frame placed at `at` that lie on the picture.
    fn overlap(&self, at: i64) -> (usize, usize) {
        let h = self.last.len() as i64;
        let from = (-at).clamp(0, h);
        let to = (self.rows.len() as i64 - at).clamp(from, h);
        (from as usize, to as usize)
    }

    /// The nearest place that explains the frame, `from` to `to` rows away from
    /// the last one, if there is no doubt about it.
    fn locate(&self, new: &Frame, from: i64, to: i64) -> Option<Fit> {
        let mut seen = Vec::new();
        let mut doubts = 0;
        for away in from..=to {
            for at in [self.at + away, self.at - away] {
                if seen.iter().any(|s: &i64| (s - at).abs() <= 2) {
                    continue;
                }
                let Some(mut fit) = self.consider(new, at) else {
                    continue;
                };
                // A row off still looks fine at the slack we allow: walk to the best.
                for _ in 0..4 {
                    let best = self.settle(new, fit);
                    if best == fit.at {
                        break;
                    }
                    fit = self.fit(new, best, 1, NEVER)?;
                }
                if seen.contains(&fit.at) {
                    continue;
                }
                seen.push(fit.at);
                let measure = self.measure(new, fit);
                if !self.supported(new, fit) || !self.local(new, fit, measure) {
                    continue;
                }
                if self.unrivalled(new, fit, to, measure) {
                    return Some(fit);
                }
                doubts += 1;
                if doubts == DOUBTS {
                    return None;
                }
            }
        }
        None
    }

    /// The fit at a place, or nothing where it is clearly poor.
    fn consider(&self, new: &Frame, at: i64) -> Option<Fit> {
        let (from, to) = self.overlap(at);
        let detail = new.detail(from, to);
        if detail < ENOUGH && at != self.at {
            return None;
        }
        if !self.plausible(new, at, from, to) {
            return None;
        }
        let limit = detail / 2 + NOISE;
        let rough = self.fit(new, at, 8, limit / 4 + CLEAR)?;
        if new.detail(rough.top, rough.end) < ENOUGH / 2 && at != self.at {
            return None;
        }
        let fit = self.fit(new, at, 1, limit)?;
        self.supported(new, fit).then_some(fit)
    }

    /// A look at a few rows, which rules out nearly every wrong place.
    fn plausible(&self, new: &Frame, at: i64, from: usize, to: usize) -> bool {
        let first = new.marks.partition_point(|&y| y < from);
        let marks = &new.marks[first..new.marks.partition_point(|&y| y < to).max(first)];
        let past = new.rows.len() - to;
        let (mut hits, mut misses) = (0, 0);
        for y in marks
            .iter()
            .step_by(marks.len().div_ceil(8).max(1))
            .copied()
        {
            let row = |y: usize| new.detail(y, y + 1);
            if self.misses(new, at, y) <= (row(y) / 3).max(2) {
                hits += 1;
            } else if new.fixed[y] > 1 && (new.fixed[y + past] > 1 || row(y + past) == 0) {
                // Neither a header of the frame nor over the picture's footer.
                misses += 1;
            }
        }
        misses <= hits
    }

    /// Whether enough detail agrees. Without any detail only a frame that did
    /// not move is accepted.
    fn supported(&self, new: &Frame, fit: Fit) -> bool {
        let agree = new.detail(fit.top, fit.end).saturating_sub(fit.cost);
        (agree >= ENOUGH && agree >= 2 * fit.cost) || (fit.at == self.at && fit.cost == 0)
    }

    /// Compares the frame placed at `at` with the picture, splitting it into a
    /// fixed header, rows that moved with the page and a fixed footer so that the
    /// cost is lowest. Gives up once the cost passes `limit`.
    fn fit(&self, new: &Frame, at: i64, step: usize, limit: u32) -> Option<Fit> {
        let h = new.rows.len();
        let (from, to) = self.overlap(at);
        // Where the frame reaches past the picture, the footer that is already in
        // the picture lies this much higher up in the frame than its own.
        let past = h - to;
        let (mut head, mut page, mut foot) = (0, 0, NEVER);
        let (mut top, mut foot_top, mut foot_from) = (from, from, to);
        for y in (from..to).step_by(step) {
            if y + h / 3 >= to {
                if page <= foot {
                    (foot, foot_top, foot_from) = (page, top, y);
                }
                foot += new.fixed[y + past] as u32;
            }
            if head < page {
                (page, top) = (head, y);
            }
            page += self.misses(new, at, y);
            head = if y < h / 3 {
                head + new.fixed[y] as u32
            } else {
                NEVER
            };
            if page.min(head).min(foot) > limit {
                return None;
            }
        }
        let (cost, top, end) = if page <= foot {
            (page, top, to)
        } else {
            (foot, foot_top, foot_from)
        };
        (cost <= limit).then_some(Fit { at, cost, top, end })
    }

    /// The place within two rows of a fit where the rows are closest, going by
    /// rows that did not change by themselves.
    fn settle(&self, new: &Frame, fit: Fit) -> i64 {
        let rows: Vec<usize> = (fit.top + 2..fit.end.saturating_sub(2))
            .step_by(1 + (fit.end - fit.top) / 512)
            .filter(|&y| self.misses(new, fit.at, y) <= 2)
            .collect();
        let distance = |at: i64| -> u32 {
            let pairs = rows.iter().filter_map(|&y| {
                let row = self.rows.get(usize::try_from(at + y as i64).ok()?)?;
                Some(new.rows[y].distance(row))
            });
            pairs.sum()
        };
        let near = [0, 1, -1, 2, -2].map(|d| fit.at + d);
        near.into_iter()
            .min_by_key(|&at| distance(at))
            .unwrap_or(fit.at)
    }

    /// Whether the rows that moved were copied or drawn again.
    fn measure(&self, new: &Frame, fit: Fit) -> &'static Measure {
        let (all, same) = (fit.top..fit.end)
            .map(|y| new.rows[y].edges(self.under(fit.at, y)))
            .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        if same * 3 >= all * 2 {
            &EXACT
        } else {
            &REDRAWN
        }
    }

    /// Whether what differs sits in a few places, as a clock or a video does. A
    /// little that differs everywhere is another part of a long list.
    fn local(&self, new: &Frame, fit: Fit, measure: &Measure) -> bool {
        let (mut rich, mut changed) = (0, 0);
        for from in (fit.top..fit.end).step_by(BAND) {
            let to = fit.end.min(from + BAND);
            let cells: u32 = (from..to)
                .map(|y| (measure.count)(&new.rows[y], self.under(fit.at, y)))
                .sum();
            let differ = cells > 3.max(new.detail(from, to) / measure.stray);
            changed += differ as u32;
            rich += (differ || new.detail(from, to) > 3) as u32;
        }
        changed * 3 <= rich
    }

    /// Whether the rows that speak for this place are found nowhere else within
    /// `reach`, neither in the picture nor in the frame. A farther place may be
    /// just as good when this one is perfect: that is what identical rows look
    /// like.
    fn unrivalled(&self, new: &Frame, fit: Fit, reach: i64, measure: &Measure) -> bool {
        // Blank rows fit anywhere and say nothing.
        let mut own: Vec<(usize, u32)> = (fit.top..fit.end)
            .filter(|&y| new.detail(y, y + 1) > 0)
            .map(|y| (y, (measure.count)(&new.rows[y], self.under(fit.at, y))))
            .collect();
        let step = own.len().div_ceil(192).max(1);
        own = own.into_iter().step_by(step).collect();
        let h = new.rows.len() as i64;
        let beaten = |at: i64, down: i64| {
            let (from, to) = self.overlap(at);
            let i = own.partition_point(|o| (o.0 as i64 + down) < from as i64);
            let j = own.partition_point(|o| (o.0 as i64 + down) < to as i64);
            let half = (j - i) * 2 >= own.len();
            if !half && (j - i) * step < 24 {
                return true;
            }
            let mine: u32 = own[i..j].iter().map(|o| o.1).sum();
            let mut theirs = 0;
            for o in &own[i..j] {
                let y = (o.0 as i64 + down) as usize;
                theirs += (measure.count)(&new.rows[y], self.under(at, y));
                if theirs >= measure.clear * mine + CLEAR {
                    return true;
                }
            }
            if mine >= measure.clear * theirs + CLEAR {
                return false;
            }
            if measure.blurry {
                let (a, b) = own[i..j].iter().fold((0, 0), |(a, b), o| {
                    let y = (o.0 as i64 + down) as usize;
                    (
                        a + new.rows[o.0].distance(self.under(fit.at, o.0)),
                        b + new.rows[y].distance(self.under(at, y)),
                    )
                });
                if b * 10 + 200 < a * 9 || (half && mine > NOISE) {
                    return false;
                }
            }
            !half || (at - self.at).abs() >= (fit.at - self.at).abs()
        };
        (self.at - reach..=self.at + reach).all(|at| {
            let down = fit.at - at;
            down.abs() <= 3 || (beaten(at, 0) && (down.abs() >= h || beaten(at, down)))
        })
    }

    /// Takes the frame from a quiet row in the middle of the shared part down.
    /// What was fixed at the bottom of the picture is replaced on the way.
    fn append(&mut self, frame: Pix, new: &Frame, fit: Fit) {
        let place = |y: usize| (fit.at + y as i64) as usize;
        let middle = (fit.top + fit.end) / 2;
        let seam = (fit.top..fit.end)
            .min_by_key(|&y| {
                new.rows[y].distance(&self.rows[place(y)]) * 8 + y.abs_diff(middle) as u32
            })
            .unwrap_or(fit.end);

        let line = self.out.w as usize * 4;
        let body = line - bar(self.out.w as usize) * 4;
        for y in seam..fit.end {
            // The edge was settled by `clean_edge`.
            self.out.data[place(y) * line..][..body].copy_from_slice(&frame.row(y as u32)[..body]);
        }
        self.out.data.truncate(place(fit.end) * line);
        self.out
            .data
            .extend_from_slice(&frame.data[fit.end * line..]);
        self.rows.truncate(place(seam));
        self.rows.extend_from_slice(&new.rows[seam..]);
        self.out.h = self.rows.len() as u32;
        set_ranges(&mut self.rows, place(seam).saturating_sub(1));
    }

    /// Where the picture and the frame show the same rows, keeps the plainer
    /// right edge of the two: the one the scroll bar does not cover.
    fn clean_edge(&mut self, frame: Pix, at: i64, (from, to): (usize, usize)) {
        let line = self.out.w as usize * 4;
        // One more pixel, to see the step from the page to the bar.
        let edge = (bar(self.out.w as usize) * 4 + 4).min(line);
        let busy = |s: &[u8]| -> u32 {
            let steps = s.iter().zip(&s[4..]);
            steps.map(|(a, b)| a.abs_diff(*b) as u32).sum()
        };
        for y in from..to {
            let old = &mut self.out.data[(at + y as i64) as usize * line..][line - edge..line];
            let new = &frame.row(y as u32)[line - edge..];
            if old != new && busy(new) < busy(old) {
                old[4..].copy_from_slice(&new[4..]);
            }
        }
    }
}

/// Width of the edge left out of matching.
fn bar(w: usize) -> usize {
    BAR.min(w / 4)
}

fn scan(p: Pix) -> Vec<Row> {
    let w = p.w as usize;
    let used = w - bar(w);
    let size = used.div_ceil(CELLS).max(8);
    let empty = Row {
        cell: [0; CELLS],
        lo: [0; CELLS],
        hi: [0; CELLS],
    };
    let mut rows = vec![empty; p.h as usize];
    for (y, row) in rows.iter_mut().enumerate() {
        let mut left = 0;
        let cells = p.row(y as u32)[..used * 4].chunks(size * 4);
        for (i, (cell, px)) in row.cell.iter_mut().zip(cells).enumerate() {
            let sum: u32 = px
                .chunks_exact(4)
                .map(|p| p[0] as u32 + 4 * p[1] as u32 + 2 * p[2] as u32)
                .sum();
            let light = (sum / (7 * px.len() as u32 / 4)) as i32;
            // The first cell keeps the plain value, the others the step from their
            // neighbor: a highlighted row then differs only where it starts.
            *cell = match i {
                0 => light,
                _ => (light - left + 128).clamp(0, 255),
            } as u8;
            left = light;
        }
    }
    set_ranges(&mut rows, 0);
    rows
}

/// Sets what a copy moved by part of a pixel may look like, from row `from` on.
fn set_ranges(rows: &mut [Row], from: usize) {
    for y in from..rows.len() {
        let above = rows[y.saturating_sub(1)].cell;
        let below = rows[(y + 1).min(rows.len() - 1)].cell;
        let Row { cell, lo, hi } = &mut rows[y];
        for i in 0..CELLS {
            let l = cell[i].min(above[i]).min(below[i]);
            let h = cell[i].max(above[i]).max(below[i]);
            let slack = SLACK + (h - l) / 2;
            lo[i] = l.saturating_sub(slack);
            hi[i] = h.saturating_add(slack);
        }
    }
}

/// Running count of cells that change both across and down. Blank rows, rules
/// and column borders have none.
fn detail(rows: &[Row]) -> Vec<u32> {
    let mut sum = 0;
    let mut out = Vec::with_capacity(rows.len() + 1);
    out.push(0);
    for y in 0..rows.len() {
        let above = &rows[y.saturating_sub(1)].cell;
        let pairs = rows[y].cell[1..].iter().zip(&above[1..]);
        sum += pairs
            .map(|(a, b)| (a.abs_diff(*b) >= DETAIL) as u8)
            .sum::<u8>() as u32;
        out.push(sum);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u32 = 600;
    const H: u32 = 400;

    fn blank(h: u32) -> Bitmap {
        Bitmap {
            w: W,
            h,
            data: vec![255; (W * h * 4) as usize],
        }
    }

    fn fill(b: &mut Bitmap, (x, y, w, h): (u32, u32, u32, u32), c: u8) {
        for row in y..(y + h).min(b.h) {
            for col in x..(x + w).min(b.w) {
                let i = ((row * b.w + col) * 4) as usize;
                b.data[i..i + 3].fill(c);
            }
        }
    }

    fn noise(n: u32) -> u32 {
        let n = (n ^ (n >> 15)).wrapping_mul(0x2c1b_3c6d);
        let n = (n ^ (n >> 12)).wrapping_mul(0x297a_2d39);
        n ^ (n >> 15)
    }

    /// Draws made-up letters, 10x14 with two-pixel strokes, the same for the same
    /// character.
    fn text(b: &mut Bitmap, x: u32, y: u32, s: &str) {
        for (i, c) in s.chars().enumerate().filter(|(_, c)| *c != ' ') {
            let shape = noise(c as u32 + 77);
            for dot in 0..28 {
                if shape >> dot & 1 == 1 {
                    let at = (x + i as u32 * 12 + dot % 4 * 2, y + dot / 4 * 2, 2, 2);
                    fill(b, at, 40);
                }
            }
        }
    }

    /// Lines of made-up words, no two alike, with a wider gap now and then.
    fn page(h: u32) -> Bitmap {
        let mut b = blank(h);
        let (mut y, mut n) = (10, 0);
        while y < h {
            let word = |i: u32| (b'a' + (noise(n * 64 + i) % 26) as u8) as char;
            let line: String = (0..15 + noise(n) % 25)
                .map(|i| if i % 6 == 5 { ' ' } else { word(i) })
                .collect();
            text(&mut b, 20, y, &line);
            n += 1;
            y += if n % 7 == 0 { 60 } else { 24 };
        }
        b
    }

    fn view(page: &Bitmap, y: u32) -> Bitmap {
        page.pix().crop(0, y, W, H)
    }

    /// Pushes views of a page at these offsets, all of them further down.
    fn grow(s: &mut Stitcher, page: &Bitmap, offsets: &[u32]) {
        for &y in offsets {
            let before = s.height();
            assert_eq!(s.push(view(page, y).pix()), Step::Grew(y + H - before));
        }
    }

    fn same(a: &Bitmap, b: &Bitmap) -> bool {
        (a.w, a.h) == (b.w, b.h) && a.data == b.data
    }

    #[test]
    fn joins_steps_of_any_size() {
        let page = page(2000);
        let mut s = Stitcher::new(view(&page, 0));
        // One row, almost a full page, and a short one at the end.
        grow(
            &mut s,
            &page,
            &[1, 2, 5, 100, 460, 700, 1040, 1360, 1593, 1600],
        );
        assert_eq!(s.push(view(&page, 1600).pix()), Step::Same);
        assert!(same(&s.finish(), &page));
    }

    #[test]
    fn moving_back_adds_nothing() {
        let page = page(1500);
        let mut s = Stitcher::new(view(&page, 200));
        for (y, step) in [
            (300, Step::Grew(100)),
            (299, Step::Back),
            (120, Step::Back),
            (120, Step::Same),
            (260, Step::Back),
            (450, Step::Grew(150)),
        ] {
            assert_eq!(s.push(view(&page, y).pix()), step);
        }
        assert!(same(&s.finish(), &page.pix().crop(0, 200, W, 650)));
    }

    #[test]
    fn keeps_header_and_footer_once() {
        let page = page(1600);
        let (mut head, mut foot) = (blank(50), blank(36));
        fill(&mut head, (0, 0, W, 48), 225);
        text(&mut head, 30, 16, "toolbar with a title");
        fill(&mut foot, (10, 4, 500, 28), 235);
        text(&mut foot, 20, 10, "write a reply");
        let inner = H - 86;
        let shot = |y: u32, minute: &str| {
            let mut data = head.data.clone();
            data.extend(page.pix().crop(0, y, W, inner).data);
            data.extend(&foot.data);
            let mut b = Bitmap { w: W, h: H, data };
            text(&mut b, 500, 16, minute);
            b
        };
        let mut s = Stitcher::new(shot(0, "0941"));
        for (y, minute) in [(40, "0941"), (240, "0942"), (241, "0942"), (500, "0942")] {
            let grown = y + H - s.height();
            assert_eq!(s.push(shot(y, minute).pix()), Step::Grew(grown));
        }
        assert_eq!(s.push(shot(300, "0943").pix()), Step::Back);
        let mut want = head.data.clone();
        want.extend(page.pix().crop(0, 0, W, 500 + inner).data);
        want.extend(&foot.data);
        let mut want = Bitmap {
            w: W,
            h: 500 + H,
            data: want,
        };
        text(&mut want, 500, 16, "0941");
        assert!(same(&s.finish(), &want));
    }

    #[test]
    fn scroll_bar_leaves_no_trace() {
        let page = page(1400);
        let shot = |y: u32, bar: Option<u8>| {
            let mut b = view(&page, y);
            if let Some(c) = bar {
                fill(&mut b, (W - 16, y * H / 1400, 12, 110), c);
            }
            b
        };
        let mut s = Stitcher::new(shot(0, None));
        for (y, c) in (1..=10).map(|i| (i * 100, if i == 1 { 200 } else { 130 })) {
            assert_eq!(s.push(shot(y, Some(c)).pix()), Step::Grew(100));
        }
        assert_eq!(s.push(shot(1000, Some(200)).pix()), Step::Same);
        assert_eq!(s.push(shot(1000, None).pix()), Step::Same);
        assert!(same(&s.finish(), &page));
    }

    #[test]
    fn small_changes_do_not_matter() {
        let page = page(1600);
        let shot = |y: u32, tick: u32| {
            let mut b = page.pix().crop(0, 0, W, 1600);
            if tick.is_multiple_of(2) {
                fill(&mut b, (200, 330, 2, 20), 0);
            }
            text(&mut b, 480, 420, &format!("{tick:02}"));
            for i in 0..24 {
                let shade = noise(tick * 100 + i) as u8;
                fill(&mut b, (300 + i % 8 * 15, 600 + i / 8 * 15, 15, 15), shade);
            }
            view(&b, y)
        };
        let mut s = Stitcher::new(shot(0, 0));
        assert_eq!(s.push(shot(0, 1).pix()), Step::Same);
        for (tick, y) in [
            (2, 30),
            (3, 110),
            (4, 200),
            (5, 300),
            (6, 390),
            (7, 480),
            (8, 580),
        ] {
            let grown = y + H - s.height();
            assert_eq!(s.push(shot(y, tick).pix()), Step::Grew(grown));
        }
        assert_eq!(s.push(shot(400, 9).pix()), Step::Back);
    }

    #[test]
    fn highlight_under_the_pointer_does_not_matter() {
        let page = page(1200);
        let shot = |y: u32| {
            let mut b = view(&page, y);
            for v in b.data[(150 * W * 4) as usize..][..(24 * W * 4) as usize].iter_mut() {
                *v = v.saturating_sub(12);
            }
            b
        };
        let mut s = Stitcher::new(shot(0));
        for y in [50, 170, 171, 300] {
            let grown = y + H - s.height();
            assert_eq!(s.push(shot(y).pix()), Step::Grew(grown));
        }
    }

    #[test]
    fn tells_rows_of_a_list_apart() {
        let mut list = blank(3000);
        for i in 0..100 {
            text(
                &mut list,
                20,
                i * 30 + 8,
                &format!("item {:03}   open   ok", i + 1),
            );
            fill(&mut list, (0, i * 30 + 29, W, 1), 220);
        }
        let mut s = Stitcher::new(view(&list, 0));
        grow(&mut s, &list, &[30, 90, 300, 317, 640]);
        // Out of reach, where most of every row still looks the same.
        for y in [1200, 1500, 2340, 2600] {
            assert_eq!(s.push(view(&list, y).pix()), Step::Lost);
        }
        grow(&mut s, &list, &[900, 1200]);
        assert!(same(&s.finish(), &list.pix().crop(0, 0, W, 1600)));
    }

    #[test]
    fn identical_rows_move_the_least() {
        let mut list = blank(2000);
        for i in 0..66 {
            text(&mut list, 20, i * 30 + 8, "nothing new here");
        }
        let mut s = Stitcher::new(view(&list, 0));
        assert_eq!(s.push(view(&list, 40).pix()), Step::Grew(10));
        // A heading makes the same step certain.
        text(&mut list, 300, 200, "heading");
        let mut s = Stitcher::new(view(&list, 0));
        assert_eq!(s.push(view(&list, 40).pix()), Step::Grew(40));
    }

    #[test]
    fn blank_rows_prove_nothing() {
        let mut page = blank(3000);
        text(&mut page, 20, 100, "the only words for a long while");
        fill(&mut page, (0, 390, W, 2), 200);
        fill(&mut page, (0, 900, W, 2), 200);
        text(&mut page, 20, 1500, "and then some more of them here");
        let mut s = Stitcher::new(view(&page, 0));
        grow(&mut s, &page, &[80]);
        for y in [200, 600, 1400] {
            assert_eq!(s.push(view(&page, y).pix()), Step::Lost);
        }
        assert_eq!(s.push(view(&page, 20).pix()), Step::Back);
        assert_eq!(s.height(), H + 80);
        let mut s = Stitcher::new(blank(H));
        assert_eq!(s.push(blank(H).pix()), Step::Same);
        assert_eq!(s.push(view(&page, 0).pix()), Step::Lost);
    }

    #[test]
    fn repeated_heading_is_no_proof() {
        let mut page = page(2400);
        for y in [150, 370, 1100] {
            fill(&mut page, (0, y - 30, W, 80), 255);
            text(&mut page, 20, y, "name       price       amount");
        }
        let mut s = Stitcher::new(view(&page, 0));
        // Only a heading at the top matches the one at the bottom of the picture.
        assert_eq!(s.push(view(&page, 1090).pix()), Step::Lost);
        assert_eq!(s.height(), H);
    }

    #[test]
    fn follows_text_drawn_between_pixels() {
        let page = page(1600);
        // `quarters` of a pixel further down than `y`.
        let shot = |y: u32, quarters: u32| {
            let (mut a, b) = (view(&page, y), view(&page, y + 1));
            for (a, b) in a.data.iter_mut().zip(&b.data) {
                *a = ((*a as u32 * (4 - quarters) + *b as u32 * quarters) / 4) as u8;
            }
            a
        };
        let mut s = Stitcher::new(shot(0, 0));
        for (y, quarters) in [(20, 2), (140, 1), (333, 3), (600, 2), (850, 0), (1100, 1)] {
            assert!(matches!(s.push(shot(y, quarters).pix()), Step::Grew(_)));
            assert!(s.height().abs_diff(y + H) <= 1, "{} at {y}", s.height());
        }
        assert_eq!(s.push(shot(500, 1).pix()), Step::Back);
    }

    #[test]
    fn replaced_content_is_lost() {
        let page = page(3000);
        let mut s = Stitcher::new(view(&page, 0));
        assert_eq!(s.push(view(&page, 2000).pix()), Step::Lost);
        assert_eq!(s.push(blank(H).pix()), Step::Lost);
        assert_eq!(s.push(page.pix().crop(0, 0, W, H - 1).pix()), Step::Lost);
        assert_eq!(s.push(page.pix().crop(0, 0, W - 1, H).pix()), Step::Lost);
        grow(&mut s, &page, &[200]);
        assert!(same(&s.finish(), &page.pix().crop(0, 0, W, H + 200)));
    }

    #[test]
    fn finds_a_far_place_again() {
        let page = page(9000);
        let mut s = Stitcher::new(view(&page, 0));
        let down: Vec<u32> = (1..=28).map(|i| i * 300).collect();
        grow(&mut s, &page, &down);
        let start = view(&page, 50);
        let steps: Vec<Step> = (0..3).map(|_| s.push(start.pix())).collect();
        assert_eq!(steps, [Step::Lost, Step::Back, Step::Same]);
        assert_eq!(s.height(), 8800);
    }

    #[test]
    fn preview_shows_the_end() {
        let mut page = page(1000);
        fill(&mut page, (0, 900, W, 100), 0);
        let mut s = Stitcher::new(view(&page, 0));
        grow(&mut s, &page, &[250, 500, 600]);
        let p = s.preview(150, 100);
        assert_eq!((p.w, p.h, p.data.len()), (150, 100, 60_000));
        assert_eq!(p.pix().at(75, 99), [0, 0, 0, 255]);
        assert_eq!(p.pix().at(0, 74), [255; 4]);
        let whole = s.preview(5000, 5000);
        assert!(same(&whole, &page));
        assert_eq!(s.preview(150, 0).h, 0);
        assert_eq!(s.preview(0, 100).data.len(), 0);
    }

    #[test]
    fn odd_sizes_do_not_panic() {
        for (w, h) in [(0, 0), (0, 5), (5, 0), (1, 1), (3, 2), (40, 1), (1, 40)] {
            let b = Bitmap {
                w,
                h,
                data: (0..w * h * 4).map(|i| noise(i) as u8).collect(),
            };
            let other = Bitmap {
                data: b.data.iter().map(|v| !v).collect(),
                ..b.clone()
            };
            let mut s = Stitcher::new(b.clone());
            s.push(other.pix());
            assert_eq!(s.push(b.pix()), Step::Same);
            s.preview(2, 2);
            assert_eq!(s.finish().h, h);
        }
    }
}
