//! Recognized text: reading order, table cells and wrapped paragraphs. Sizes
//! are judged against the height of the text, never in fixed points.

use crate::geom::Rect;
use serde::{Deserialize, Serialize};

/// A run of characters without a space, and where it stands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub r: Rect,
    /// Empty for a word hidden in the middle of a line, see [`within`].
    pub s: String,
}

/// One visual line; the cells of a table row are one line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub r: Rect,
    pub words: Vec<Word>,
    /// Lines of one wrapped paragraph share a number; 0 when the line stands alone.
    pub para: u32,
}

/// Puts recognized pieces in reading order: pieces at the same height with a wide gap are cells of one row (joined by a tab), side-by-side columns of prose are read one after the other, wrapped lines get the same `para`.
pub fn arrange(mut raw: Vec<Line>) -> Vec<Line> {
    raw.retain(|l| l.words.iter().any(|w| !w.s.is_empty()));
    let mut out = Vec::with_capacity(raw.len());
    region(raw, &mut out, &mut 0);
    out
}

/// The text. `join` removes the line breaks that only exist because the paragraph wrapped (one space instead; a word hyphenated at the break is put back together); breaks in tables, code and lists stay.
pub fn prose(lines: &[Line], join: bool) -> String {
    let mut out = String::new();
    let indent = indents(lines);
    for (i, l) in lines.iter().enumerate() {
        if i > 0 {
            if !join || !same_para(&lines[i - 1], l) {
                out.push('\n');
            } else if split_word(&out, l) {
                out.pop();
            } else {
                out.push(' ');
            }
        }
        out.extend(std::iter::repeat_n(' ', indent[i]));
        for (j, w) in l.words.iter().enumerate() {
            if j > 0 && is_cell(lines, i, j) {
                out.push('\t');
            } else if j > 0 && !w.s.is_empty() && !out.ends_with('\t') {
                out.push(' ');
            }
            out.push_str(&w.s);
        }
    }
    out
}

/// Whether `join` would change anything.
pub fn wraps(lines: &[Line]) -> bool {
    lines.windows(2).any(|p| same_para(&p[0], &p[1]))
}

/// The words whose centre is inside `area`, without those a part of which is `hidden`: text under a blur must not leak, and half a word can give the rest away. A hidden word between two others keeps its place with an empty string, so that the hole is not taken for the gap between two cells.
pub fn within(lines: &[Line], area: Rect, hidden: &[Rect]) -> Vec<Line> {
    let mut out = Vec::new();
    for l in lines {
        let mut words: Vec<Word> = Vec::new();
        let mut kept = 0;
        for w in l.words.iter().filter(|w| area.contains(w.r.center())) {
            // Vision's boxes reach a little into the next word; that much does not count.
            let third = w.r.h / 3.;
            let shown = !w.s.is_empty()
                && !hidden.iter().any(|h| {
                    let common = h.intersect(w.r);
                    common.w > third && common.h > third
                });
            if shown || kept > 0 {
                let s = if shown { w.s.clone() } else { String::new() };
                words.push(Word { r: w.r, s });
            }
            if shown {
                kept = words.len();
            }
        }
        words.truncate(kept);
        if let Some(r) = words.iter().map(|w| w.r).reduce(Rect::union) {
            let para = l.para;
            out.push(Line { r, words, para });
        }
    }
    out
}

/// Reads one part of the page. It is cut into runs of lines that leave the same vertical gutters free; in each run the gutters between columns of prose split it, the others are gaps between cells.
fn region(mut cells: Vec<Line>, out: &mut Vec<Line>, para: &mut u32) {
    if cells.is_empty() {
        return;
    }
    let mut hs: Vec<f32> = cells.iter().map(|c| c.r.h).collect();
    hs.sort_by(f32::total_cmp);
    let gutter = hs[hs.len() / 2];
    let edge = cells.iter().map(|c| c.r.right()).fold(f32::MIN, f32::max);
    cells.sort_by(|a, b| a.r.y.total_cmp(&b.r.y));

    let mut cells = cells.into_iter().peekable();
    let (mut run, mut cols) = (Vec::new(), Vec::new());
    while let Some(first) = cells.next() {
        let mut bottom = first.r.bottom();
        let mut band = vec![first];
        while let Some(c) = cells.next_if(|c| c.r.y < bottom) {
            bottom = bottom.max(c.r.bottom());
            band.push(c);
        }
        let own = columns(band.iter().map(|c| (c.r.x, c.r.right())).collect(), gutter);
        let both = columns(cols.iter().chain(&own).copied().collect(), gutter);
        if both.len() == 1 && (cols.len() > 1 || own.len() > 1) {
            finish(std::mem::take(&mut run), &cols, edge, out, para);
            cols = own;
        } else {
            cols = both;
        }
        run.append(&mut band);
    }
    finish(run, &cols, edge, out, para);
}

/// The stretches of x that text covers; ones closer than `gutter` are one.
fn columns(mut spans: Vec<(f32, f32)>, gutter: f32) -> Vec<(f32, f32)> {
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    spans.dedup_by(|b, a| {
        let near = b.0 - a.1 < gutter;
        if near {
            a.1 = a.1.max(b.1);
        }
        near
    });
    spans
}

fn finish(run: Vec<Line>, cols: &[(f32, f32)], edge: f32, out: &mut Vec<Line>, para: &mut u32) {
    let mut rest = run;
    let mut start = 0;
    for i in 1..cols.len() {
        let at = cols[i].0;
        let (left, right): (Vec<_>, Vec<_>) = rest.iter().partition(|c| c.r.x < at);
        let next = |c: &&&Line| c.r.x <= cols[i].1;
        let last = |c: &&&Line| c.r.x >= cols[i - 1].0;
        if apart(&left, &right)
            || flows(left.iter().filter(last)) && flows(right.iter().filter(next))
        {
            let (left, right) = rest.into_iter().partition(|c| c.r.x < at);
            region(left, out, para);
            rest = right;
            start = i;
        }
    }
    if start > 0 {
        return region(rest, out, para);
    }
    let mut lines = rows(rest);
    number(&mut lines, edge, para);
    out.append(&mut lines);
}

/// Whether two sides are unrelated: cells of a table share their heights, the lines of independent columns pass each other.
fn apart(left: &[&Line], right: &[&Line]) -> bool {
    let (few, many) = if left.len() < right.len() {
        (left, right)
    } else {
        (right, left)
    };
    let (mut level, mut passing) = (0, 0);
    for a in few {
        let mut beside = many.iter().filter(|b| overlap(a.r, b.r) > 0.).peekable();
        if beside.peek().is_some() {
            let off = |b: &Line| (a.r.center().y - b.r.center().y).abs();
            if beside.any(|b| off(b) < 0.4 * a.r.h.min(b.r.h)) {
                level += 1;
            } else {
                passing += 1;
            }
        }
    }
    passing * 2 > level
}

/// Whether one column is mostly wrapped paragraphs.
fn flows<'a>(col: impl Iterator<Item = &'a &'a Line>) -> bool {
    let col: Vec<&Line> = col.copied().collect();
    let edge = col.iter().map(|l| l.r.right()).fold(f32::MIN, f32::max);
    let n = col
        .windows(2)
        .filter(|p| follows(p[0], p[1]) && full(p[0], p[1], edge));
    let n = n.count();
    n > 0 && n * 3 >= col.len()
}

/// How far two rectangles share the same height.
fn overlap(a: Rect, b: Rect) -> f32 {
    a.bottom().min(b.bottom()) - a.y.max(b.y)
}

/// Joins pieces at the same height into lines, top to bottom.
fn rows(mut cells: Vec<Line>) -> Vec<Line> {
    cells.sort_by(|a, b| a.r.center().y.total_cmp(&b.r.center().y));
    let mut rows: Vec<(Rect, Vec<Line>)> = Vec::new();
    for c in cells {
        match rows.last_mut() {
            Some((r, row))
                if overlap(*r, c.r) > r.h.min(c.r.h) / 2.
                    && row.iter().all(|o| {
                        o.r.right().min(c.r.right()) - o.r.x.max(c.r.x) < o.r.w.min(c.r.w) / 2.
                    }) =>
            {
                *r = r.union(c.r);
                row.push(c);
            }
            _ => rows.push((c.r, vec![c])),
        }
    }
    rows.into_iter()
        .map(|(r, mut row)| {
            row.sort_by(|a, b| a.r.x.total_cmp(&b.r.x));
            let words = row.into_iter().flat_map(|c| c.words).collect();
            Line { r, words, para: 0 }
        })
        .collect()
}

/// Gives the lines of each wrapped paragraph a number. `edge` is the right edge of the column.
fn number(lines: &mut [Line], edge: f32, para: &mut u32) {
    let pitch = |p: &[Line]| p[1].r.center().y - p[0].r.center().y;
    let mut from = 0;
    while from < lines.len() {
        let mut to = from + 1;
        while to < lines.len()
            && follows(&lines[to - 1], &lines[to])
            && (to - from < 2 || pitch(&lines[to - 1..]) < 1.25 * pitch(&lines[to - 2..]))
        {
            to += 1;
        }
        let block = &mut lines[from..to];
        let own = block.iter().map(|l| l.r.right()).fold(f32::MIN, f32::max);
        for i in 1..block.len() {
            let (a, b) = (&block[i - 1], &block[i]);
            // A block narrower than its column shows its edge only by its own longest line.
            if full(a, b, edge) || full(a, b, own) && !ends(a) {
                if a.para == 0 {
                    *para += 1;
                    block[i - 1].para = *para;
                }
                block[i].para = *para;
            }
        }
        from = to;
    }
}

/// Whether `b` stands under `a` the way the next line of a paragraph does.
fn follows(a: &Line, b: &Line) -> bool {
    let (lo, hi) = (a.r.h.min(b.r.h), a.r.h.max(b.r.h));
    let pitch = b.r.center().y - a.r.center().y;
    let shift = b.r.x - a.r.x;
    let aligned = shift.abs() < 0.7 * hi
        || (shift < 0. && shift > -3. * hi)
        || (shift > 0. && shift < 3. * hi && listed(a));
    let gap = |l: &Line| (1..l.words.len()).any(|j| gap(l, j) > 1.);
    aligned
        && hi < 1.5 * lo
        && (0.77..1.3).contains(&(pace(a) / pace(b)))
        && pitch > 0.6 * hi
        && pitch < 2. * hi
        && a.r.w > 12. * lo
        && !listed(b)
        && !coded(a)
        && !coded(b)
        && !gap(a)
        && !gap(b)
}

/// The width of a letter, which tells the size of the type better than the height of the box. A Hangul or Chinese character counts as two.
fn pace(l: &Line) -> f32 {
    let letters = |w: &Word| {
        w.s.chars()
            .map(|c| 1 + (c >= '\u{1100}') as usize)
            .sum::<usize>()
    };
    l.r.w / l.words.iter().map(|w| letters(w) + 1).sum::<usize>() as f32
}

/// Whether the first word of `b` had no room left at the end of `a`.
fn full(a: &Line, b: &Line, edge: f32) -> bool {
    a.r.right() + b.words[0].r.w + a.r.h > edge
}

/// Whether the line ends a sentence.
fn ends(l: &Line) -> bool {
    let s = l.words.last().map_or("", |w| &w.s);
    s.trim_end_matches(['"', '\'', ')', '”', '’'])
        .ends_with(['.', '!', '?', ':', ';', '…', '。'])
}

/// Whether the line starts with a bullet or a number.
fn listed(l: &Line) -> bool {
    let s = l.words[0].s.as_str();
    let rest = s.trim_start_matches(|c: char| c.is_ascii_digit());
    let numbered = rest.len() < s.len()
        && rest.len() + 3 >= s.len()
        && rest.starts_with(['.', ')'])
        && !rest[1..].starts_with(|c: char| c.is_ascii_digit());
    numbered || matches!(s, "-" | "*" | "•" | "·" | "●" | "○" | "◦" | "▪" | "–")
}

/// Whether the line looks like code.
fn coded(l: &Line) -> bool {
    let (mut all, mut marks) = (0, 0);
    for c in l.words.iter().flat_map(|w| w.s.chars()) {
        all += 1;
        marks += "{}[]()<>=;|\\$_`".contains(c) as usize;
    }
    let last = l.words.last().and_then(|w| w.s.chars().last());
    marks * 10 > all || matches!(last, Some('{' | '}' | ';'))
}

fn same_para(a: &Line, b: &Line) -> bool {
    a.para != 0 && a.para == b.para
}

/// Whether `out` stops at a hyphen in the middle of a word that goes on in `next`.
fn split_word(out: &str, next: &Line) -> bool {
    let mut end = out.chars().rev();
    matches!(end.next(), Some('-' | '‐' | '\u{ad}'))
        && end.next().is_some_and(char::is_alphabetic)
        && next.words[0].s.starts_with(char::is_lowercase)
}

/// The space before word `j`, in heights of the text.
fn gap(l: &Line, j: usize) -> f32 {
    let (a, b) = (l.words[j - 1].r, l.words[j].r);
    (b.x - a.right()) / ((a.h + b.h) / 2.).max(1.)
}

/// Whether word `j` of line `i` starts a new cell: the space before it is wide, or fair and lined up with one in the row above or below.
fn is_cell(lines: &[Line], i: usize, j: usize) -> bool {
    let wide = gap(&lines[i], j);
    if !(0.7..1.8).contains(&wide) {
        return wide >= 1.8;
    }
    let (a, b) = (lines[i].words[j - 1].r, lines[i].words[j].r);
    let near = [i.checked_sub(1), Some(i + 1)];
    near.into_iter()
        .flatten()
        .filter_map(|n| lines.get(n))
        .any(|l| {
            (1..l.words.len()).any(|k| {
                let (c, d) = (l.words[k - 1].r, l.words[k].r);
                gap(l, k) > 0.7
                    && ((b.x - d.x).abs() < b.h / 2. || (b.right() - d.right()).abs() < b.h / 2.)
                    && (a.center().y - c.center().y).abs() < 4. * a.h
            })
        })
}

/// How many spaces each line of code is indented by, 0 for everything else.
fn indents(lines: &[Line]) -> Vec<usize> {
    // The width of one character, when the line is long enough to tell.
    let pace = |l: &Line| {
        let n = l
            .words
            .iter()
            .map(|w| w.s.chars().count() + 1)
            .sum::<usize>()
            - 1;
        let ascii = l.words.iter().all(|w| w.s.is_ascii());
        (n >= 8 && ascii).then(|| l.r.w / n as f32)
    };
    let mut out = vec![0; lines.len()];
    let mut from = 0;
    while from < lines.len() {
        let mut to = from + 1;
        let head = &lines[from];
        if let Some(step) = pace(head).filter(|_| coded(head)) {
            while to < lines.len() {
                let (a, b) = (&lines[to - 1], &lines[to]);
                let down = b.r.y - a.r.y;
                let even = pace(b).is_none_or(|p| (p / step - 1.).abs() < 0.08);
                if b.para != 0 || !even || down <= 0. || down > 4. * head.r.h {
                    break;
                }
                to += 1;
            }
            let left = lines[from..to]
                .iter()
                .map(|l| l.r.x)
                .fold(f32::MAX, f32::min);
            for i in from..to {
                out[i] = ((lines[i].r.x - left) / step).round() as usize;
            }
        }
        from = to;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::rect;

    /// A piece of 14 pt text: a letter is 7 pt wide, a Hangul character 14, a space 4.
    fn at(x: f32, y: f32, s: &str) -> Line {
        let mut left = x;
        let mut words = Vec::new();
        for w in s.split(' ') {
            let wide = |c: char| if c.is_ascii() { 7. } else { 14. };
            let r = rect(left, y, w.chars().map(wide).sum(), 14.);
            left = r.right() + 4.;
            words.push(Word { r, s: w.into() });
        }
        let r = words.iter().map(|w| w.r).reduce(Rect::union).unwrap();
        Line { r, words, para: 0 }
    }

    fn text(raw: Vec<Line>) -> String {
        prose(&arrange(raw), true)
    }

    #[test]
    fn nothing() {
        assert_eq!(arrange(vec![]), vec![]);
        assert_eq!(prose(&[], true), "");
        assert!(!wraps(&[]));
        assert_eq!(within(&[], rect(0., 0., 9., 9.), &[]), vec![]);
        let hollow = Line {
            r: Rect::default(),
            words: vec![],
            para: 0,
        };
        assert_eq!(arrange(vec![hollow]), vec![]);
    }

    #[test]
    fn columns_on_one_grid_are_read_one_after_the_other() {
        let left = [
            "The left column has to be read",
            "to its very end by all of us",
            "first.",
        ];
        let right = [
            "The right column comes to its",
            "turn only after that is done",
            "too.",
        ];
        let mut raw = vec![at(
            0.,
            0.,
            "A title above both of the columns, wider than one",
        )];
        for i in 0..3 {
            raw.push(at(240., 40. + 22. * i as f32, right[i]));
            raw.push(at(0., 40. + 22. * i as f32, left[i]));
        }
        assert_eq!(
            text(raw),
            "A title above both of the columns, wider than one\n\
             The left column has to be read to its very end by all of us first.\n\
             The right column comes to its turn only after that is done too."
        );
    }

    #[test]
    fn unrelated_columns_with_their_own_heights() {
        let raw = (0..4).flat_map(|i| {
            let y = i as f32;
            [
                at(0., y * 30., &format!("nav {i}")),
                at(120., 9. + y * 24., &format!("item {i}")),
            ]
        });
        assert_eq!(
            text(raw.collect()),
            "nav 0\nnav 1\nnav 2\nnav 3\nitem 0\nitem 1\nitem 2\nitem 3"
        );
    }

    #[test]
    fn messages_on_alternate_sides_stay_in_turn() {
        let side = [0., 200., 0., 200.];
        let raw = (0..4).map(|i| at(side[i], i as f32 * 30., &format!("say {i}")));
        assert_eq!(text(raw.collect()), "say 0\nsay 1\nsay 2\nsay 3");
    }

    #[test]
    fn table_with_missing_cells() {
        let raw = vec![
            at(460., 35., "48 ms"),
            at(0., 0., "기기"),
            at(460., 1., "첫 표지"),
            at(580., 0., "전체 표지"),
            at(580., 36., "112 ms"),
            at(0., 34., "iPhone 17 Pro"),
            at(0., 70., "iPhone 15"),
            at(580., 71., "184 ms"),
            at(0., 105., "iPad Air"),
        ];
        let lines = arrange(raw);
        assert_eq!(
            prose(&lines, true),
            "기기\t첫 표지\t전체 표지\niPhone 17 Pro\t48 ms\t112 ms\niPhone 15\t184 ms\niPad Air"
        );
        assert!(!wraps(&lines));
    }

    #[test]
    fn narrow_gaps_are_cells_only_when_they_line_up() {
        let row = |y, a: &str, b: &str| vec![at(0., y, a), at(56., y, b)];
        let rows = [row(0., "open", "/library"), row(22., "paint", "first")].concat();
        assert_eq!(text(rows), "open\t/library\npaint\tfirst");
        assert_eq!(text(row(0., "이도현", "오전 11:20")), "이도현 오전 11:20");
    }

    #[test]
    fn paragraph_then_list() {
        let raw = vec![
            at(
                0.,
                0.,
                "책을 닫고 보관함으로 돌아오면 표지 자리가 잠깐 비었다가",
            ),
            at(0., 23., "채워집니다. iPhone 15에서만 보입니다."),
            at(
                0.,
                63.,
                "이미지 객체는 메모리에 남아 있는데, 화면에 다시 붙는",
            ),
            at(0., 86., "순간 새로 풉니다."),
            at(
                0.,
                109.,
                "1. 보관함에서 책을 열고 왼쪽 끝에서 밀어 돌아오는 것이",
            ),
            at(18., 132., "첫 순서입니다."),
            at(0., 155., "2. 표지 자리를 봅니다."),
            at(0., 178., "3. 끝."),
        ];
        let lines = arrange(raw);
        assert!(wraps(&lines));
        assert_eq!(
            prose(&lines, true),
            "책을 닫고 보관함으로 돌아오면 표지 자리가 잠깐 비었다가 채워집니다. iPhone 15에서만 보입니다.\n\
             이미지 객체는 메모리에 남아 있는데, 화면에 다시 붙는 순간 새로 풉니다.\n\
             1. 보관함에서 책을 열고 왼쪽 끝에서 밀어 돌아오는 것이 첫 순서입니다.\n\
             2. 표지 자리를 봅니다.\n\
             3. 끝."
        );
        assert_eq!(prose(&lines, false).lines().count(), 8);
    }

    #[test]
    fn uneven_baselines_stay_one_line() {
        let raw = vec![
            at(50., 3., "184 ms,"),
            at(0., 0., "빈 화면"),
            at(100., 5., "기준 32"),
            at(0., 22., "다음 줄"),
        ];
        assert_eq!(text(raw), "빈 화면 184 ms, 기준 32\n다음 줄");
    }

    #[test]
    fn hyphen_at_the_break() {
        let raw = vec![
            at(0., 0., "Pictures taken while scroll-"),
            at(0., 22., "ing are put together."),
        ];
        let lines = arrange(raw);
        assert_eq!(
            prose(&lines, true),
            "Pictures taken while scrolling are put together."
        );
        assert_eq!(
            prose(&lines, false),
            "Pictures taken while scroll-\ning are put together."
        );
    }

    #[test]
    fn code_keeps_breaks_and_indentation() {
        let mono = |col: usize, row: usize, s: &str| {
            let mut l = at(0., row as f32 * 20., s);
            let mut left = col as f32 * 8.;
            for w in &mut l.words {
                w.r = rect(left, w.r.y, w.s.len() as f32 * 8., 14.);
                left = w.r.right() + 8.;
            }
            l.r = l.words.iter().map(|w| w.r).reduce(Rect::union).unwrap();
            l
        };
        let raw = vec![
            mono(0, 0, "fn main() {"),
            mono(4, 1, "let all = list.iter().sum::<f32>();"),
            mono(4, 3, "if all > 1.0 {"),
            mono(8, 4, "stop(all);"),
            mono(4, 5, "}"),
            mono(0, 6, "}"),
        ];
        assert_eq!(
            text(raw),
            "fn main() {\n    let all = list.iter().sum::<f32>();\n    if all > 1.0 {\n        stop(all);\n    }\n}"
        );
    }

    #[test]
    fn hidden_words_do_not_leak() {
        let lines = arrange(vec![
            at(0., 0., "테스트 계정: jian.seo@example.com 입니다"),
            at(0., 40., "iPhone 15"),
            at(200., 40., "71 ms"),
            at(300., 40., "184 ms"),
        ]);
        let all = rect(0., 0., 999., 999.);
        assert_eq!(within(&lines, all, &[]), lines);
        let mail = lines[0].words[2].r;
        let seen = within(&lines, all, &[mail, rect(190., 38., 70., 20.)]);
        // The hole in the sentence is a space, the empty cell keeps its column.
        assert_eq!(
            prose(&seen, true),
            "테스트 계정: 입니다\niPhone 15\t\t184 ms"
        );
        assert!(!serde_json::to_string(&seen).unwrap().contains("jian"));
        assert_eq!(within(&lines, all, &[all]), vec![]);
        // Covering only the end of the address hides all of it.
        let end = rect(mail.right() - 12., mail.y, 12., mail.h);
        assert!(!prose(&within(&lines, all, &[end]), true).contains('@'));
        let right = within(&lines, rect(190., 30., 80., 40.), &[]);
        assert_eq!(prose(&right, true), "71 ms");
        assert_eq!(right[0].r, lines[1].words[2].r.union(lines[1].words[3].r));
    }
}
