//! Blocks read off the pixels, for apps that tell nothing about themselves.
//!
//! The picture is read as a grid of nodes about a point apart. Neighbors with no
//! edge between them, looked for in every pixel on the way, are one flat area.
//! What an area encloses is a card, a table, a picture or a piece of a letter.

use std::ops::Range;
use std::thread;

use crate::bitmap::Pix;
use crate::blocks::{Block, Kind};
use crate::geom::{rect, Rect};

/// Channel steps up to this are a gradient, larger ones are an edge.
const FLAT: u8 = 2;

// What is known of a node: no edge to the one on its left or above, the same
// window as those, or no window at all.
const LEFT: u8 = 1;
const UP: u8 = 2;
const NEAR_LEFT: u8 = 4;
const NEAR_UP: u8 = 8;
const OUT: u8 = 16;

/// Size and place of a set of nodes; the far corner is the last node in it.
#[derive(Clone, Copy)]
struct Stat {
    n: u32,
    /// Index of its first node, row by row.
    first: u32,
    x0: u16,
    y0: u16,
    x1: u16,
    y1: u16,
}

impl Stat {
    fn add(&mut self, o: Stat) {
        self.n += o.n;
        self.first = self.first.min(o.first);
        self.x0 = self.x0.min(o.x0);
        self.y0 = self.y0.min(o.y0);
        self.x1 = self.x1.max(o.x1);
        self.y1 = self.y1.max(o.y1);
    }
}

/// Runs `f` over bands of whole rows in parallel; it gets the first row.
fn bands<T: Send, D: Send>(
    rows: usize,
    width: usize,
    data: &mut [D],
    f: impl Fn(usize, &mut [D]) -> T + Sync,
) -> Vec<T> {
    let n = thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(8);
    let each = rows.div_ceil(n).max(16);
    thread::scope(|s| {
        let f = &f;
        let jobs: Vec<_> = data
            .chunks_mut(each * width)
            .enumerate()
            .map(|(i, part)| s.spawn(move || f(i * each, part)))
            .collect();
        jobs.into_iter()
            .map(|j| j.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    })
}

/// Marks the channels where two runs of pixels differ by an edge.
fn steps(a: &[u8], b: &[u8], out: &mut [u8]) {
    for ((o, a), b) in out.iter_mut().zip(a).zip(b) {
        *o |= (a.abs_diff(*b) > FLAT) as u8;
    }
}

/// A window or the menu bar, in pixels, back to front.
struct Top {
    r: Rect,
    radius: f32,
    z: i32,
}

impl Top {
    /// From where to where it reaches in the pixel row `y`; short at rounded corners.
    fn span(&self, y: f32) -> Option<(f32, f32)> {
        let mid = y + 0.5;
        if mid < self.r.y || mid >= self.r.bottom() {
            return None;
        }
        let up = (self.radius - (mid - self.r.y).min(self.r.bottom() - mid)).max(0.);
        let inset = self.radius - (self.radius * self.radius - up * up).max(0.).sqrt();
        Some((self.r.x + inset, self.r.right() - inset))
    }
}

/// The front window at every node of a row, counted from 1; 0 is the desktop.
fn owners(y: usize, s: usize, tops: &[Top], out: &mut [u16]) {
    out.fill(0);
    for (i, top) in tops.iter().enumerate() {
        let Some((from, to)) = top.span((y * s) as f32) else {
            continue;
        };
        let at = |x: f32| ((x / s as f32).ceil().max(0.) as usize).min(out.len());
        let (a, b) = (at(from), at(to));
        if a < b {
            out[a..b].fill(i as u16 + 1);
        }
    }
}

/// Compares every node with the one on its left and the one above.
fn links(p: Pix, s: usize, gw: usize, gh: usize, tops: &[Top]) -> Vec<u8> {
    let mut out = vec![0u8; gw * gh];
    bands(gh, gw, &mut out, |y0, part| {
        let len = p.w as usize * 4;
        let (mut side, mut down) = (vec![0u8; len], vec![0u8; len]);
        let (mut own, mut above) = (vec![0u16; gw], vec![0u16; gw]);
        if y0 > 0 {
            owners(y0 - 1, s, tops, &mut above);
        }
        for (i, bits) in part.chunks_mut(gw).enumerate() {
            let y = y0 + i;
            owners(y, s, tops, &mut own);
            side.fill(0);
            down.fill(0);
            let row = p.row((y * s) as u32);
            steps(row, &row[4..], &mut side);
            if y > 0 {
                for j in (y - 1) * s..y * s {
                    steps(p.row(j as u32), p.row(j as u32 + 1), &mut down);
                }
            }
            for x in 0..gw {
                let mut b = if own[x] == 0 { OUT } else { 0 };
                if x > 0 && own[x] == own[x - 1] {
                    b |= NEAR_LEFT;
                    if own[x] > 0 && side[(x - 1) * s * 4..x * s * 4].iter().all(|v| *v == 0) {
                        b |= LEFT;
                    }
                }
                if y > 0 && own[x] == above[x] {
                    b |= NEAR_UP;
                    if own[x] > 0 && down[x * s * 4..][..4].iter().all(|v| *v == 0) {
                        b |= UP;
                    }
                }
                bits[x] = b;
            }
            std::mem::swap(&mut own, &mut above);
        }
    });
    out
}

/// The root of a set, shortening the way there for the next time.
fn find(p: &mut [u32], mut i: u32) -> u32 {
    while p[i as usize] != i {
        let up = p[p[i as usize] as usize];
        p[i as usize] = up;
        i = up;
    }
    i
}

/// Joins two sets; the smaller index stays the root.
fn join(p: &mut [u32], a: u32, b: u32) -> u32 {
    let (a, b) = (find(p, a), find(p, b));
    p[a.max(b) as usize] = a.min(b);
    a.min(b)
}

/// Numbers the connected areas of a grid; `joined` tells whether a node belongs
/// with the one to its left and the one above.
fn components(
    w: usize,
    h: usize,
    joined: impl Fn(usize) -> (bool, bool) + Sync,
) -> (Vec<u32>, Vec<Stat>) {
    let mut ids = vec![0u32; w * h];
    let parts = bands(h, w, &mut ids, |y0, p| {
        let base = y0 * w;
        let mut run = 0;
        for i in 0..p.len() {
            let (left, up) = joined(base + i);
            if !left {
                run = i as u32;
            }
            p[i] = run;
            if up && i >= w {
                run = join(p, run, (i - w) as u32);
            }
        }
        // Roots come first, so what an entry points at already holds its number.
        let mut stats: Vec<Stat> = Vec::new();
        for i in 0..p.len() {
            let (x, y) = ((i % w) as u16, (y0 + i / w) as u16);
            let one = Stat {
                n: 1,
                first: (base + i) as u32,
                x0: x,
                y0: y,
                x1: x,
                y1: y,
            };
            if p[i] == i as u32 {
                p[i] = stats.len() as u32;
                stats.push(one);
            } else {
                p[i] = p[p[i] as usize];
                stats[p[i] as usize].add(one);
            }
        }
        (y0, stats)
    });
    let mut starts = Vec::with_capacity(parts.len());
    let mut n = 0;
    for (y0, stats) in &parts {
        starts.push((*y0, n));
        n += stats.len() as u32;
    }
    let mut map: Vec<u32> = (0..n).collect();
    for pair in starts.windows(2) {
        let [(_, before), (y0, start)] = [pair[0], pair[1]];
        for i in y0 * w..(y0 + 1) * w {
            if joined(i).1 {
                join(&mut map, before + ids[i - w], start + ids[i]);
            }
        }
    }
    let mut out: Vec<Stat> = Vec::new();
    for (i, s) in parts.into_iter().flat_map(|(_, s)| s).enumerate() {
        if map[i] == i as u32 {
            map[i] = out.len() as u32;
            out.push(s);
        } else {
            map[i] = map[map[i] as usize];
            out[map[i] as usize].add(s);
        }
    }
    bands(h, w, &mut ids, |y0, part| {
        let start = starts[starts.partition_point(|s| s.0 <= y0) - 1].1;
        for v in part {
            *v = map[(start + *v) as usize];
        }
    });
    (ids, out)
}

/// Pairs of areas that touch, in both directions and sorted; `outside` is the
/// number of everything beyond the windows.
fn neighbors(w: usize, h: usize, ids: &[u32], bits: &[u8], outside: u32) -> Vec<(u32, u32)> {
    let mut rows = vec![(); h];
    let parts = bands(h, 1, &mut rows, |y0, part| {
        let mut out: Vec<(u32, u32)> = Vec::new();
        let mut last = [(0, 0); 2];
        for i in y0 * w..(y0 + part.len()) * w {
            let id = ids[i];
            let mut add = |slot: usize, a: u32, b: u32| {
                if a != b && last[slot] != (a, b) {
                    last[slot] = (a, b);
                    out.push((a.min(b), a.max(b)));
                }
            };
            for (slot, first, near, gap) in [(0, i % w == 0, NEAR_LEFT, 1), (1, i < w, NEAR_UP, w)]
            {
                if first {
                    add(slot, id, outside);
                } else if bits[i] & near != 0 {
                    add(slot, id, ids[i - gap]);
                } else {
                    add(slot, id, outside);
                    add(slot, ids[i - gap], outside);
                }
            }
            if i % w == w - 1 || i >= w * (h - 1) {
                add(0, id, outside);
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    });
    let mut out: Vec<(u32, u32)> = parts.concat();
    out.extend_from_within(..);
    let n = out.len() / 2;
    for e in &mut out[n..] {
        *e = (e.1, e.0);
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Something with an outline: a flat area with all it encloses, or whatever
/// lies on a flat area as one piece.
#[derive(Clone, Copy)]
struct Shape {
    s: Stat,
    /// The largest flat area in it; no nodes if there is none.
    main: Stat,
    /// The flat area around it.
    on: Option<u32>,
    /// Reaches the edge of what is seen of its window.
    open: bool,
}

/// Taking one area out of the picture cuts what it encloses off from the
/// outside; one walk over the neighbors finds all those cuts.
fn shapes(stats: &[Stat], flat: &[bool], edges: &[(u32, u32)]) -> Vec<Shape> {
    let n = stats.len();
    let mut start = vec![0; n + 2];
    for e in edges {
        start[e.0 as usize + 1] += 1;
    }
    for i in 0..=n {
        start[i + 1] += start[i];
    }
    let mut next = start.clone();
    let (mut seen, mut low) = (vec![0u32; n + 1], vec![0u32; n + 1]);
    // What was reached through an area, and the area with only its own contents.
    let mut sub: Vec<(Stat, Stat)> = (stats.iter().zip(flat))
        .map(|(s, f)| (*s, if *f { *s } else { Stat { n: 0, ..*s } }))
        .collect();
    let mut filled = sub.clone();
    let mut out = Vec::new();
    let mut clock = 1;
    seen[n] = 1;
    low[n] = 1;
    let mut stack = vec![n];
    while let Some(&v) = stack.last() {
        if next[v] < start[v + 1] {
            let to = edges[next[v]].1 as usize;
            next[v] += 1;
            if seen[to] == 0 {
                clock += 1;
                seen[to] = clock;
                low[to] = clock;
                stack.push(to);
            } else {
                low[v] = low[v].min(seen[to]);
            }
            continue;
        }
        stack.pop();
        let Some(&up) = stack.last() else { break };
        low[up] = low[up].min(low[v]);
        let enclosed = up != n && low[v] >= seen[up];
        if flat[v] || !enclosed {
            // Text cut off by the edge of its window still lies on one area only.
            let mut around = edges[start[v]..start[v + 1]]
                .iter()
                .map(|e| e.1)
                .filter(|&e| e as usize != n && flat[e as usize]);
            let on = around
                .next()
                .filter(|_| !flat[v] && around.next().is_none());
            let (s, main) = filled[v];
            out.push(Shape {
                s,
                main,
                on,
                open: !enclosed,
            });
        }
        if up == n {
            continue;
        }
        let (s, main) = sub[v];
        if enclosed {
            filled[up].0.add(s);
            if flat[up] {
                let on = Some(up as u32);
                out.push(Shape {
                    s,
                    main,
                    on,
                    open: false,
                });
            }
        }
        sub[up].0.add(s);
        if main.n > sub[up].1.n {
            sub[up].1 = main;
        }
    }
    out
}

/// A piece of a letter, a letter or a word, then a line of them.
#[derive(Clone, Copy)]
struct Ink {
    s: Stat,
    on: u32,
    pieces: u32,
}

/// Cuts pieces on one background into lines: at empty rows, then at gaps wider
/// than a space, and again, since columns do not share their rows. The menu bar
/// is one row of names and icons, closer together than columns are.
fn cut(ink: &mut [Ink], pt: f32, bar: bool, out: &mut Vec<Ink>) {
    let tall = ink.iter().map(|g| g.s.y1 - g.s.y0 + 1).max().unwrap_or(1) as f32;
    for (across, gap) in [
        (false, (1.5 * pt).max(tall * 0.15)),
        (true, (8. * pt).max(tall * if bar { 0.8 } else { 1.25 })),
    ]
    .into_iter()
    .skip(bar as usize)
    {
        let ends = |g: &Ink| {
            if across {
                (g.s.x0, g.s.x1)
            } else {
                (g.s.y0, g.s.y1)
            }
        };
        ink.sort_unstable_by_key(|g| ends(g).0);
        let mut reach = 0;
        let mut from = 0;
        let mut cuts = Vec::new();
        for (i, g) in ink.iter().enumerate() {
            if i > 0 && ends(g).0 as f32 - reach as f32 - 1. >= gap {
                cuts.push(from..i);
                from = i;
            }
            reach = reach.max(ends(g).1);
        }
        if from > 0 {
            cuts.push(from..ink.len());
            for c in cuts {
                cut(&mut ink[c], pt, bar, out);
            }
            return;
        }
    }
    let mut line = ink[0];
    for g in &ink[1..] {
        line.s.add(g.s);
        line.pieces += g.pieces;
    }
    out.push(line);
}

/// A hairline drawn across one flat area, in nodes.
#[derive(Clone, Copy)]
struct Rule {
    on: u32,
    x0: usize,
    x1: usize,
    y: usize,
}

/// Hairlines at least `min` nodes long, from top to bottom.
fn rules(w: usize, h: usize, bits: &[u8], ids: &[u32], flat: &[bool], min: usize) -> Vec<Rule> {
    let mut rows = vec![(); h];
    let parts = bands(h, 1, &mut rows, |y0, part| {
        let mut out = Vec::new();
        for y in y0.max(1)..(y0 + part.len()).min(h - 1) {
            let mut from = 0;
            for x in 0..=w {
                let i = y * w + x;
                if x < w && bits[i] & (LEFT | UP | NEAR_UP) == LEFT | NEAR_UP {
                    continue;
                }
                if x - from >= min {
                    let mid = y * w + (from + x) / 2;
                    // The line itself has nodes only when it falls on a sampled row.
                    let below = ids[if flat[ids[mid] as usize] {
                        mid
                    } else {
                        mid + w
                    }];
                    if flat[below as usize] && ids[mid - w] == below {
                        out.push(Rule {
                            on: below,
                            x0: from,
                            x1: x,
                            y,
                        });
                    }
                }
                from = x;
            }
        }
        out
    });
    parts.concat()
}

/// What the pixels say about one block, before it has its final name.
#[derive(Clone, Copy)]
struct Found {
    kind: Kind,
    r: Rect,
    z: i32,
    /// Nodes in it, without a border and its largest flat area, and which part
    /// of `r` they fill.
    n: u32,
    rest: u32,
    solid: f32,
}

impl Found {
    /// Square, but for the round corners of a card or a small pill.
    fn boxy(&self) -> bool {
        let (thin, long) = (self.r.w.min(self.r.h), self.r.w.max(self.r.h));
        let corners = if thin <= 36. && long > 1.5 * thin {
            0.215
        } else {
            0.054
        };
        self.solid >= 0.97 - corners * thin / long
    }
}

/// A text line without its air.
#[derive(Clone, Copy)]
struct Line {
    r: Rect,
    z: i32,
    on: u32,
    n: u32,
    pieces: u32,
}

/// The exact pixel edges of an outline known to a node.
fn snap(p: Pix, s: usize, o: Stat) -> Rect {
    let (w, h) = (p.w as usize, p.h as usize);
    let edge = |lo: usize, hi: usize, size: usize, side: Range<usize>, down: bool| {
        let step = |j: usize| {
            let quarter = side.len() / 4;
            let mid = side.start + quarter..side.end - quarter;
            let every = (mid.len() / 16).max(1);
            let cut = mid
                .clone()
                .step_by(every)
                .filter(|&i| {
                    let at = |j: usize| {
                        if down {
                            p.at(i as u32, j as u32)
                        } else {
                            p.at(j as u32, i as u32)
                        }
                    };
                    let (a, b) = (at(j), at(j + 1));
                    a.iter().zip(b).any(|(a, b)| a.abs_diff(b) > FLAT)
                })
                .count();
            cut * 4 >= mid.len().div_ceil(every)
        };
        let from = lo * s;
        let first = (from.saturating_sub(s)..from)
            .find(|&j| step(j))
            .map_or(from, |j| j + 1);
        let to = hi * s;
        let last = (to..(to + s).min(size - 1))
            .rev()
            .find(|&j| step(j))
            .map_or(to + s, |j| j + 1);
        (first as f32, last.min(size) as f32)
    };
    let (x0, x1, y0, y1) = (o.x0 as usize, o.x1 as usize, o.y0 as usize, o.y1 as usize);
    let (l, r) = edge(x0, x1, w, y0 * s..(y1 * s + 1), false);
    let (t, b) = edge(y0, y1, h, x0 * s..(x1 * s + 1), true);
    rect(l, t, r - l, b - t)
}

/// How far apart two edges may be and still be the same one, in points.
const SAME: f32 = 3.;
/// Taller things are not text.
const TALL: f32 = 48.;
/// The smallest outline worth a click.
const MIN: f32 = 14.;
/// A picture is read at one node per point, or fewer to stay under this many.
const NODES: usize = 4_000_000;

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= SAME
}

fn same(a: Rect, b: Rect) -> bool {
    a.covers(b, SAME) && b.covers(a, SAME)
}

/// Text line boxes come from Vision; this finds the flat panels, cards, table
/// rows, images and groups lines into paragraphs. Text on a flat background is
/// found here too, and more exactly, so `lines` only adds text on pictures and
/// on the desktop, and may be empty.
pub fn blocks(p: Pix, k: f32, lines: &[Rect], windows: &[Block]) -> Vec<Block> {
    if p.w < 2 || p.h < 2 || !(k > 0. && k.is_finite()) {
        return Vec::new();
    }
    let mut tops: Vec<Top> = windows
        .iter()
        .filter(|b| matches!(b.kind, Kind::Window | Kind::MenuBar))
        .map(|b| Top {
            r: b.r.scale(k),
            radius: b.radius * k,
            z: b.z,
        })
        .collect();
    tops.sort_by_key(|t| t.z);
    let mut s = (k.round() as usize).max(1);
    let (w, h) = (p.w as usize, p.h as usize);
    while w * h / (s * s) > NODES || w.max(h) / s >= u16::MAX as usize {
        s += 1;
    }
    let (gw, gh) = (w.div_ceil(s), h.div_ceil(s));
    let nodes = k / s as f32; // per point
    let whole = rect(0., 0., p.w as f32 / k, p.h as f32 / k);
    let bits = links(p, s, gw, gh, &tops);
    let (shapes, rules) = outlines(&bits, gw, gh, nodes);
    let top_at = |x: f32, y: f32| {
        tops.iter()
            .rfind(|t| t.span(y).is_some_and(|(a, b)| x >= a && x < b))
    };
    let z_of = |o: Stat| {
        let (x, y) = (o.first as usize % gw * s, o.first as usize / gw * s);
        top_at(x as f32, y as f32).map_or(-1, |t| t.z)
    };
    let points = |o: Stat| {
        let (w, h) = (o.x1 - o.x0 + 1, o.y1 - o.y0 + 1);
        rect(o.x0 as f32, o.y0 as f32, w as f32, h as f32).scale(1. / nodes)
    };

    // The real corner may be rounder than told, which leaves a sliver of what is behind.
    let in_corner = |r: Rect| {
        let c = r.center();
        tops.iter().filter(|t| t.radius > 0.).any(|t| {
            let (r, reach) = (t.r.scale(1. / k), (t.radius / k).max(28.));
            let x = (c.x - r.x).abs().min((c.x - r.right()).abs());
            let y = (c.y - r.y).abs().min((c.y - r.bottom()).abs());
            x < reach && y < reach
        })
    };

    // Letters apart from everything else.
    let mut ink: Vec<Ink> = Vec::new();
    let mut found: Vec<(Stat, Found)> = Vec::new();
    for o in &shapes {
        let r = points(o.s);
        let (thin, long) = (r.w.min(r.h), r.w.max(r.h));
        if thin <= 2.5 && long > 24. || o.open && in_corner(r) {
            continue;
        }
        let solid = o.s.n as f32 / (nodes * nodes) / r.area();
        if let Some(on) =
            o.on.filter(|_| r.h <= TALL && !(thin >= 20. && solid >= 0.9))
        {
            let busy = (o.s.y0 as usize..=o.s.y1 as usize)
                .flat_map(|y| &bits[y * gw + o.s.x0 as usize..=y * gw + o.s.x1 as usize])
                .filter(|&&b| b & (LEFT | UP) != LEFT | UP)
                .count() as u32;
            if busy as f32 >= 0.4 * o.s.n as f32 {
                ink.push(Ink {
                    s: o.s,
                    on,
                    pieces: 1,
                });
                continue;
            }
        }
        if thin >= MIN && solid >= 0.7 {
            let main = points(o.main);
            let border = if same(main, r) {
                r.area() - main.area()
            } else {
                0.
            };
            let known = o.main.n + (border * nodes * nodes) as u32;
            let f = Found {
                kind: Kind::Panel,
                r,
                z: 0,
                n: o.s.n,
                rest: o.s.n.saturating_sub(known),
                solid,
            };
            found.push((o.s, f));
        }
    }
    ink.sort_unstable_by_key(|g| g.on);
    let in_bar = |z: i32| windows.iter().any(|b| b.kind == Kind::MenuBar && b.z == z);
    let mut cuts = Vec::new();
    for part in ink.chunk_by_mut(|a, b| a.on == b.on) {
        cut(part, nodes, in_bar(z_of(part[0].s)), &mut cuts);
    }
    let fill = |l: &Line| l.n as f32 / (nodes * nodes) / l.r.area();
    let mut text: Vec<Line> = cuts
        .iter()
        .map(|g| Line {
            r: points(g.s),
            z: z_of(g.s),
            on: g.on,
            n: g.s.n,
            pieces: g.pieces,
        })
        // One tall piece is a drawing, say the line of a chart, and far apart
        // specks are noise, but for the icons of the menu bar.
        .filter(|l| l.r.h >= 5. && l.r.w >= 5. && (l.pieces > 1 || l.r.h <= 30.))
        .filter(|l| fill(l) >= 0.15 || in_bar(l.z))
        .collect();
    // The hole of a large letter.
    let all = text.clone();
    text.retain(|l| l.pieces > 2 || !all.iter().any(|o| o.on != l.on && o.r.covers(l.r, 0.)));

    // The outermost of nested outlines stands for all of them.
    found.sort_unstable_by_key(|(o, _)| std::cmp::Reverse(o.n));
    let mut flats: Vec<Found> = Vec::new();
    for (o, mut f) in found {
        if flats.iter().any(|g| same(g.r, f.r))
            || tops
                .iter()
                .any(|t| same(t.r.scale(1. / k).intersect(whole), f.r))
            || text.iter().any(|l| l.r.covers(f.r, SAME))
        {
            continue;
        }
        f.r = snap(p, s, o).scale(1. / k);
        f.z = z_of(o);
        flats.push(f);
    }
    name_images(&mut flats, &text);
    let pictures: Vec<Rect> = flats
        .iter()
        .filter(|f| f.kind == Kind::Image)
        .map(|f| f.r)
        .collect();
    flats.retain(|f| {
        f.boxy() && f.r.w.min(f.r.h) >= 24.
            || !pictures.iter().any(|p| *p != f.r && p.covers(f.r, 1.))
    });
    // Drawings are made of strokes too: on a picture only what Vision saw, or
    // what is as wide, low and dense as small letters, is text.
    text.retain(|l| {
        l.r.w > 1.2 * l.r.h && l.r.h <= 24. && (0.3..=0.8).contains(&fill(l))
            || lines.iter().any(|v| !v.intersect(l.r).is_empty())
            || !pictures.iter().any(|p| p.covers(l.r, 1.))
    });
    for &r in lines {
        let c = r.center();
        if r.h >= 6.
            && r.h <= TALL
            && r.w >= 1.5 * r.h
            && !text.iter().any(|l| !l.r.intersect(r).is_empty())
        {
            text.push(Line {
                r,
                z: top_at(c.x * k, c.y * k).map_or(-1, |t| t.z),
                on: u32::MAX,
                n: 0,
                pieces: 1,
            });
        }
    }
    stack_rows(&mut flats);
    ruled_rows(&rules, nodes, &text, &mut flats);

    let mut out: Vec<Block> = flats.iter().map(|f| Block::new(f.kind, f.r, f.z)).collect();
    let mut airy = |kind: Kind, r: Rect, z: i32| {
        let around = tops
            .iter()
            .find(|t| t.z == z)
            .map_or(whole, |t| t.r.scale(1. / k));
        out.push(Block::new(
            kind,
            r.grow(6., 3.).intersect(around).intersect(whole),
            z,
        ));
    };
    text.sort_by(|a, b| a.r.y.total_cmp(&b.r.y));
    for l in &text {
        airy(Kind::Line, l.r, l.z);
    }
    for (r, z) in paragraphs(&text) {
        airy(Kind::Paragraph, r, z);
    }
    out
}

/// The outlines and hairlines of a picture, from which neighbors are alike.
fn outlines(bits: &[u8], w: usize, h: usize, nodes: f32) -> (Vec<Shape>, Vec<Rule>) {
    let (mut ids, stats) = components(w, h, |i| (bits[i] & LEFT != 0, bits[i] & UP != 0));
    // Flat areas large enough to be a background keep their number, the rest
    // melts into pieces of letters and pictures.
    const NONE: u32 = u32::MAX;
    let (area, side) = ((120. * nodes * nodes) as u32, (8. * nodes) as u16);
    let class: Vec<u32> = stats
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let wide = s.n >= area && s.x1 - s.x0 >= side && s.y1 - s.y0 >= side;
            if wide {
                i as u32
            } else {
                NONE
            }
        })
        .collect();
    bands(h, w, &mut ids, |_, part| {
        for v in part {
            *v = class[*v as usize];
        }
    });
    let (pieces, stats) = components(w, h, |i| {
        (
            bits[i] & NEAR_LEFT != 0 && ids[i] == ids[i - 1],
            bits[i] & NEAR_UP != 0 && ids[i] == ids[i - w],
        )
    });
    let flat: Vec<bool> = stats
        .iter()
        .map(|s| ids[s.first as usize] != NONE)
        .collect();
    let edges = neighbors(w, h, &pieces, bits, stats.len() as u32);
    let mut all = shapes(&stats, &flat, &edges);
    all.retain(|o| bits[o.s.first as usize] & OUT == 0);
    let lines = rules(w, h, bits, &pieces, &flat, (60. * nodes) as usize);
    (all, lines)
}

/// A picture is an outline whose contents are neither text nor square panels.
fn name_images(flats: &mut [Found], text: &[Line]) {
    for i in 0..flats.len() {
        let f = flats[i];
        let mut inner: Vec<&Found> = Vec::new();
        // Larger ones come first.
        for g in &flats[i + 1..] {
            if g.boxy() && f.r.covers(g.r, 0.) && !inner.iter().any(|o| o.r.covers(g.r, 0.)) {
                inner.push(g);
            }
        }
        let letters: u32 = text
            .iter()
            .filter(|l| f.r.covers(l.r, 0.) && !inner.iter().any(|g| g.r.covers(l.r, 0.)))
            .map(|l| l.n)
            .sum();
        let known = letters + inner.iter().map(|g| g.n).sum::<u32>();
        let art = f.rest.saturating_sub(known) as f32 / f.n as f32;
        let least = if f.r.w.min(f.r.h) >= 40. { 0.03 } else { 0.3 };
        if art >= least {
            flats[i].kind = Kind::Image;
        }
    }
}

/// Names a run of rows and the table around them.
fn add_table(rows: &[Rect], z: i32, flats: &mut Vec<Found>) {
    let r = rows.iter().fold(rows[0], |a, b| a.union(*b));
    match flats.iter_mut().find(|f| f.z == z && same(f.r, r)) {
        Some(f) => f.kind = Kind::Table,
        None => flats.push(Found {
            kind: Kind::Table,
            r,
            z,
            n: 0,
            rest: 0,
            solid: 1.,
        }),
    }
    for &r in rows {
        flats.push(Found {
            kind: Kind::Row,
            r,
            z,
            n: 0,
            rest: 0,
            solid: 1.,
        });
    }
}

/// Three or more panels of one width right under each other are table rows;
/// panels of one height side by side are the cells of one.
fn stack_rows(flats: &mut Vec<Found>) {
    let mut cells: Vec<usize> = (0..flats.len())
        .filter(|&i| {
            let f = &flats[i];
            f.kind == Kind::Panel && f.boxy() && f.r.h >= 16. && f.r.h <= 160.
        })
        .collect();
    cells.sort_by(|&a, &b| flats[a].r.x.total_cmp(&flats[b].r.x));
    let mut strips: Vec<(Rect, i32, Vec<usize>)> = Vec::new();
    for i in cells {
        let f = flats[i];
        let next_to = strips.iter_mut().find(|(r, z, _)| {
            *z == f.z && close(r.y, f.r.y) && close(r.h, f.r.h) && close(r.right(), f.r.x)
        });
        match next_to {
            Some((r, _, of)) => {
                *r = r.union(f.r);
                of.push(i);
            }
            None => strips.push((f.r, f.z, vec![i])),
        }
    }
    strips.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
    let mut stacks: Vec<Vec<usize>> = Vec::new();
    for (i, (r, z, _)) in strips.iter().enumerate() {
        let on = stacks.iter_mut().find(|s| {
            let (last, lz, _) = &strips[s[s.len() - 1]];
            lz == z
                && close(last.bottom(), r.y)
                && close(last.x, r.x)
                && close(last.w, r.w)
                && last.h.max(r.h) <= 3. * last.h.min(r.h)
        });
        match on {
            Some(s) => s.push(i),
            None => stacks.push(vec![i]),
        }
    }
    let mut gone = Vec::new();
    for s in stacks.iter().filter(|s| s.len() >= 3) {
        let rows: Vec<Rect> = s.iter().map(|&i| strips[i].0).collect();
        gone.extend(s.iter().flat_map(|&i| &strips[i].2));
        add_table(&rows, strips[s[0]].1, flats);
    }
    gone.sort_unstable();
    for i in gone.into_iter().rev() {
        flats.swap_remove(i);
    }
}

/// Rows with only a hairline between them.
fn ruled_rows(rules: &[Rule], nodes: f32, text: &[Line], flats: &mut Vec<Found>) {
    let mut sets: Vec<Vec<Rule>> = Vec::new();
    for r in rules {
        let gap = |l: &Rule| (r.y - l.y) as f32 / nodes;
        let set = sets.iter_mut().find(|s| {
            let l = &s[s.len() - 1];
            l.on == r.on
                && close(l.x0 as f32 / nodes, r.x0 as f32 / nodes)
                && close(l.x1 as f32 / nodes, r.x1 as f32 / nodes)
                && (18. ..=160.).contains(&gap(l))
        });
        match set {
            Some(s) => s.push(*r),
            None => sets.push(vec![*r]),
        }
    }
    for s in sets.iter().filter(|s| s.len() >= 3) {
        let (x0, x1) = (s[0].x0 as f32 / nodes, s[0].x1 as f32 / nodes);
        let mut at: Vec<f32> = s.iter().map(|r| r.y as f32 / nodes).collect();
        // How far below `top` the text of a row starts, and in which window.
        let start = |top: f32, bottom: f32| {
            let row = rect(x0, top, x1 - x0, bottom - top);
            text.iter()
                .filter(|l| l.on == s[0].on && row.covers(l.r, 0.))
                .map(|l| (l.r.y - top, l.z))
                .min_by(|a, b| a.0.total_cmp(&b.0))
        };
        let Some((pad, z)) = start(at[1], at[2]) else {
            continue;
        };
        // The first and the last row often have no line of their own on the outside.
        let (gap, first, last) = (at[1] - at[0], at[0], at[at.len() - 1]);
        if at.windows(2).all(|p| close(p[1] - p[0], gap)) {
            let alike = |top: f32| start(top, top + gap).is_some_and(|(p, _)| close(p, pad));
            if alike(first - gap) {
                at.insert(0, first - gap);
            }
            if alike(last) {
                at.push(last + gap);
            }
        }
        let rows: Vec<Rect> = at
            .windows(2)
            .map(|p| rect(x0, p[0], x1 - x0, p[1] - p[0]))
            .collect();
        add_table(&rows, z, flats);
    }
}

/// Lines of one size close under each other on one background, with whatever
/// stands between them; `text` is sorted from top to bottom.
fn paragraphs(text: &[Line]) -> Vec<(Rect, i32)> {
    struct Group {
        r: Rect,
        last: Line,
        n: usize,
    }
    let mut all: Vec<Group> = Vec::new();
    for l in text {
        let above = all.iter_mut().rev().find(|g| {
            let (tall, low) = (g.last.r.h.max(l.r.h), g.last.r.h.min(l.r.h));
            let gap = l.r.y - g.last.r.bottom();
            let shared = g.r.right().min(l.r.right()) - g.r.x.max(l.r.x);
            g.last.on == l.on
                && g.last.z == l.z
                && tall <= 1.6 * low
                && gap > -0.2 * tall
                && gap <= 0.95 * tall
                && shared >= 0.5 * g.r.w.min(l.r.w)
        });
        match above {
            Some(g) => {
                g.r = g.r.union(l.r);
                g.last = *l;
                g.n += 1;
            }
            None => all.push(Group {
                r: l.r,
                last: *l,
                n: 1,
            }),
        }
    }
    // Columns of a listing run into each other: they are one text.
    let mut i = 0;
    while i < all.len() {
        let g = &all[i];
        let hit = (0..all.len()).find(|&j| {
            let o = &all[j];
            j != i
                && g.n > 1
                && o.last.on == g.last.on
                && o.last.z == g.last.z
                && !o.r.intersect(g.r).is_empty()
        });
        let Some(j) = hit else {
            i += 1;
            continue;
        };
        let (low, high) = (i.min(j), i.max(j));
        let o = all.swap_remove(high);
        all[low].r = all[low].r.union(o.r);
        all[low].n += o.n;
        i = 0;
    }
    all.into_iter()
        .filter(|g| g.n > 1)
        .map(|g| (g.r, g.last.z))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitmap::Bitmap;

    /// A 400 x 300 pt picture at `k` pixels per point.
    struct Canvas {
        b: Bitmap,
        k: f32,
    }

    impl Canvas {
        fn new(k: f32, color: u32) -> Self {
            let (w, h) = ((400. * k) as u32, (300. * k) as u32);
            let data = vec![0; (w * h * 4) as usize];
            let mut c = Canvas {
                b: Bitmap { w, h, data },
                k,
            };
            c.fill(rect(0., 0., 400., 300.), color);
            c
        }

        fn fill(&mut self, r: Rect, color: u32) {
            let r = r.scale(self.k);
            for y in r.y as usize..r.bottom() as usize {
                for x in r.x as usize..r.right() as usize {
                    let i = (y * self.b.w as usize + x) * 4;
                    let [b, g, r, _] = color.to_le_bytes();
                    self.b.data[i..i + 4].copy_from_slice(&[b, g, r, 255]);
                }
            }
        }

        /// A border one pixel wide inside `r`.
        fn border(&mut self, r: Rect, color: u32, inside: u32) {
            self.fill(r, color);
            self.fill(r.grow(-1. / self.k, -1. / self.k), inside);
        }

        /// Strokes the size of letters, 12 pt high.
        fn text(&mut self, x: f32, y: f32, letters: usize, color: u32) {
            for i in 0..letters {
                let x = x + i as f32 * 8.;
                self.fill(rect(x, y, 2., 12.), color);
                self.fill(rect(x, y + 5., 5., 2.), color);
            }
        }

        fn found(&self, windows: &[Block]) -> Vec<(Kind, Rect, i32)> {
            blocks(self.b.pix(), self.k, &[], windows)
                .into_iter()
                .map(|b| (b.kind, b.r, b.z))
                .collect()
        }
    }

    fn window(r: Rect, z: i32) -> Block {
        Block::new(Kind::Window, r, z)
    }

    fn whole() -> Vec<Block> {
        vec![window(rect(0., 0., 400., 300.), 1)]
    }

    fn has(all: &[(Kind, Rect, i32)], kind: Kind, r: Rect) -> bool {
        all.iter()
            .any(|b| b.0 == kind && b.1.covers(r, 1.1) && r.covers(b.1, 1.1))
    }

    #[test]
    fn finds_a_bordered_table_and_its_rows_in_light_and_dark() {
        for k in [1., 2., 3.] {
            for (back, line, ink) in [
                (0xffffff, 0xe4e4e2, 0x222222),
                (0x1e1e1e, 0x2b2b2b, 0xcccccc),
            ] {
                // An odd pixel, which falls between two nodes.
                let r = rect(41. / k, 41. / k, 300., 121.);
                let mut c = Canvas::new(k, back);
                c.border(r, line, back);
                for i in 0..4 {
                    let y = r.y + i as f32 * 30.;
                    if i > 0 {
                        c.fill(rect(r.x, y, r.w, 1. / k), line);
                    }
                    c.text(r.x + 12., y + 9., 6, ink);
                    c.text(r.x + 200., y + 9., 3, ink);
                }
                let all = c.found(&whole());
                assert!(has(&all, Kind::Table, r), "{k} {all:?}");
                for i in 0..4 {
                    let y = r.y + i as f32 * 30.;
                    assert!(has(&all, Kind::Row, rect(r.x, y, r.w, 30.)), "{k} {all:?}");
                }
                let count = |kind| all.iter().filter(|b| b.0 == kind).count();
                assert_eq!(count(Kind::Line), 8);
                assert_eq!(all.len(), 13, "{all:?}");
            }
        }
    }

    #[test]
    fn rows_between_hairlines_include_the_first_and_the_last() {
        let mut c = Canvas::new(2., 0xffffff);
        for i in 0..4 {
            let y = 40. + i as f32 * 40.;
            c.text(60., y + 14., 10, 0x222222);
            if i > 0 {
                c.fill(rect(50., y, 300., 0.5), 0xe8e8e8);
            }
        }
        let all = c.found(&whole());
        assert!(
            has(&all, Kind::Table, rect(50., 40., 300., 160.)),
            "{all:?}"
        );
        assert_eq!(all.iter().filter(|b| b.0 == Kind::Row).count(), 4);
    }

    #[test]
    fn groups_close_lines_and_leaves_far_ones_and_columns_alone() {
        let mut c = Canvas::new(2., 0xffffff);
        c.text(20., 20., 15, 0x222222);
        c.text(20., 40., 9, 0x222222);
        c.text(20., 90., 12, 0x222222);
        c.text(260., 26., 5, 0x222222);
        let all = c.found(&whole());
        let of = |kind| -> Vec<Rect> { all.iter().filter(|b| b.0 == kind).map(|b| b.1).collect() };
        assert_eq!(of(Kind::Line).len(), 4, "{all:?}");
        assert_eq!(of(Kind::Paragraph).len(), 1, "{all:?}");
        assert!(
            has(&all, Kind::Paragraph, rect(14., 17., 129., 38.)),
            "{all:?}"
        );
    }

    #[test]
    fn tells_a_picture_from_a_card_with_text() {
        let (card, cover) = (rect(20., 20., 160., 120.), rect(220., 20., 80., 116.));
        let mut c = Canvas::new(2., 0xffffff);
        c.border(card, 0xe4e4e2, 0xffffff);
        c.text(32., 32., 12, 0x222222);
        c.fill(cover, 0x223355);
        c.fill(rect(240., 60., 30., 11.), 0xffcc66);
        c.fill(rect(250., 71., 11., 40.), 0xffcc66);
        c.text(228., 30., 6, 0xffffff);
        let all = c.found(&whole());
        assert!(has(&all, Kind::Panel, card), "{all:?}");
        assert!(has(&all, Kind::Image, cover), "{all:?}");
        assert_eq!(all.len(), 4, "{all:?}");
    }

    #[test]
    fn a_hidden_part_belongs_to_the_window_in_front() {
        // Two windows of one color, and a panel of the back one that runs under
        // the front one.
        let (back, front) = (rect(20., 20., 200., 200.), rect(160., 60., 200., 200.));
        let mut c = Canvas::new(2., 0x808080);
        c.fill(back, 0xffffff);
        c.fill(rect(40., 80., 180., 60.), 0xf0f0ee);
        c.fill(front, 0xffffff);
        c.fill(rect(180., 90., 100., 60.), 0xf0f0ee);
        let all = c.found(&[window(front, 2), window(back, 1)]);
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(all
            .iter()
            .any(|b| b.2 == 1 && b.1 == rect(40., 80., 120., 60.)));
        assert!(all
            .iter()
            .any(|b| b.2 == 2 && b.1 == rect(180., 90., 100., 60.)));
    }

    #[test]
    fn vision_adds_text_only_where_none_was_found() {
        let mut c = Canvas::new(2., 0x808080);
        let front = rect(100., 100., 200., 100.);
        c.fill(front, 0xffffff);
        c.text(120., 120., 8, 0x222222);
        let seen = [
            rect(119., 119., 62., 14.),
            rect(10., 10., 50., 14.),
            rect(10., 200., 40., 40.),
        ];
        let all = blocks(c.b.pix(), 2., &seen, &[window(front, 1)]);
        let got: Vec<_> = all.iter().map(|b| (b.kind, b.z)).collect();
        assert_eq!(got, [(Kind::Line, -1), (Kind::Line, 1)]);
    }

    #[test]
    fn odd_input_gives_nothing() {
        for (w, h) in [(0, 0), (1, 1), (2, 2), (1, 50), (700, 2), (3, 90)] {
            let data = vec![255; w as usize * h as usize * 4];
            let r = rect(0., 0., w as f32, h as f32);
            assert!(blocks(Pix::new(w, h, &data), 1., &[], &[window(r, 0)]).is_empty());
        }
        let c = Canvas::new(1., 0xffffff);
        assert!(blocks(c.b.pix(), 0., &[], &whole()).is_empty());
        assert!(blocks(c.b.pix(), 1., &[], &[]).is_empty());
        // Nothing but noise.
        let mut n = 1u32;
        let data: Vec<u8> = (0..400 * 300 * 4)
            .map(|_| {
                n = n.wrapping_mul(1664525).wrapping_add(1013904223);
                (n >> 24) as u8
            })
            .collect();
        assert!(blocks(Pix::new(400, 300, &data), 1., &[], &whole()).len() < 5);
    }
}
