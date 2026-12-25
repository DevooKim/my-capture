//! The blocks of a frozen screen and the rules for picking one under the pointer.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::geom::{Pt, Rect};

/// What a block is, as far as accessibility or the pixels can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    Line,
    Title,
    Paragraph,
    Row,
    Image,
    Control,
    Panel,
    Table,
    Code,
    List,
    Group,
    Body,
    Window,
    MenuBar,
    Screen,
    Area,
}

impl Kind {
    /// The name shown next to the block.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Line => "줄",
            Kind::Title => "제목",
            Kind::Paragraph => "문단",
            Kind::Row => "행",
            Kind::Image => "이미지",
            Kind::Control => "버튼",
            Kind::Panel => "패널",
            Kind::Table => "표",
            Kind::Code => "코드",
            Kind::List => "목록",
            Kind::Group => "그룹",
            Kind::Body => "본문",
            Kind::Window => "창",
            Kind::MenuBar => "메뉴 막대",
            Kind::Screen => "화면",
            Kind::Area => "영역",
        }
    }

    /// The unit the wheel steps through, from a line (0) to the screen (5).
    pub fn rank(self) -> u8 {
        match self {
            Kind::Line => 0,
            Kind::Title | Kind::Paragraph | Kind::Row | Kind::Image | Kind::Control => 1,
            Kind::Panel | Kind::Table | Kind::Code | Kind::List | Kind::Group => 2,
            Kind::Body => 3,
            Kind::Window | Kind::MenuBar => 4,
            Kind::Screen | Kind::Area => 5,
        }
    }

    /// How much the name says, so that the better of two names for one place is
    /// kept: what only accessibility can tell, then what pixels can also tell,
    /// then a nameless group, then the bare shapes that pixels fall back to.
    fn weight(self) -> u8 {
        match self {
            Kind::Window | Kind::MenuBar | Kind::Screen | Kind::Area => 5,
            Kind::Title | Kind::Control | Kind::Code | Kind::List | Kind::Body => 4,
            Kind::Paragraph | Kind::Row | Kind::Image | Kind::Table => 3,
            Kind::Group => 2,
            Kind::Line => 1,
            Kind::Panel => 0,
        }
    }
}

/// A rectangle that one click captures.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub kind: Kind,
    /// Points, from the display's top left.
    pub r: Rect,
    /// The window it belongs to: larger is nearer, -1 for the whole screen.
    pub z: i32,
    /// CGWindowID, only on the Window block itself.
    pub window: Option<u32>,
    pub radius: f32,
    /// A scroll area; scrolling capture offers only these.
    pub scrolls: bool,
}

impl Block {
    /// A square-cornered block inside the window at `z`.
    pub fn new(kind: Kind, r: Rect, z: i32) -> Self {
        Self {
            kind,
            r,
            z,
            window: None,
            radius: 0.,
            scrolls: false,
        }
    }
}

/// Blocks under a point from the smallest to the largest; only those of the
/// front window there, plus the screen.
pub fn path(blocks: &[Block], p: Pt) -> Vec<Block> {
    let mut under: Vec<&Block> = blocks.iter().filter(|b| b.r.contains(p)).collect();
    let front = under
        .iter()
        .filter(|b| matches!(b.kind, Kind::Window | Kind::MenuBar))
        .map(|b| b.z)
        .max()
        .unwrap_or(-1);
    under.retain(|b| b.z == front || b.kind == Kind::Screen);
    under.sort_by(|a, b| {
        let size = a.r.area().total_cmp(&b.r.area());
        size.then(a.kind.rank().cmp(&b.kind.rank()))
    });
    under.into_iter().cloned().collect()
}

/// Leaves out of a path what looks like another block in it, so that every
/// step to a larger or a smaller one can be seen. An accessibility tree has
/// many groups that only add a few points around one another. The better name
/// stays, the smaller one between equals, and the held one always.
pub fn thin(path: &[Block], held: Option<&Block>) -> Vec<Block> {
    const LARGER: f32 = 1.5;
    /// How far a block may stick out of a larger one and still be in it.
    const OVER: f32 = 16.;
    let mut order: Vec<usize> = (0..path.len()).collect();
    order.sort_by_key(|&i| (Some(&path[i]) != held, Reverse(path[i].kind.weight())));
    let mut kept: Vec<usize> = Vec::new();
    for i in order {
        let whole = path[i].kind.rank() >= 4;
        let apart = |&k: &usize| {
            let (small, large) = (&path[i.min(k)], &path[i.max(k)]);
            // A page is almost as large as its window, but not the same.
            let named = small.kind.weight() >= 3 && large.kind.rank() >= 4;
            let least = if named { 1.03 } else { LARGER };
            large.r.covers(small.r, OVER) && large.r.area() >= small.r.area() * least
        };
        if whole || kept.iter().all(apart) {
            kept.push(i);
        }
    }
    kept.sort();
    kept.into_iter().map(|i| path[i].clone()).collect()
}

/// Makes steps of scrolling: every notch of a wheel is one, and so is every
/// push on a trackpad. Only a long push makes more.
#[derive(Default)]
pub struct Wheel {
    far: f32,
    way: f32,
    last: Option<Instant>,
    /// This push has made its first step.
    begun: bool,
}

impl Wheel {
    /// `by` points further; `first` of them are the first step of a push.
    pub fn turn(&mut self, by: f32, first: f32, now: Instant) -> isize {
        // Notches come further apart than the events of one smooth movement.
        const PAUSE: Duration = Duration::from_millis(40);
        const MORE: f32 = 120.;
        if by == 0. {
            return 0;
        }
        let paused = self.last.replace(now).is_none_or(|t| now - t > PAUSE);
        let back = by * std::mem::replace(&mut self.way, by) < 0.;
        if back || (paused && self.begun) {
            (self.far, self.begun) = (0., false);
        }
        self.far += by;
        if self.far.abs() < if self.begun { MORE } else { first } {
            return 0;
        }
        (self.far, self.begun) = (0., true);
        by.signum() as isize
    }
}

/// Which entry of `path` to show: the held block if it is still in the path,
/// else the first of at least `rank`.
pub fn level(path: &[Block], rank: u8, held: Option<&Block>) -> usize {
    held.and_then(|h| path.iter().position(|b| b == h))
        .or_else(|| path.iter().position(|b| b.kind.rank() >= rank))
        .unwrap_or(0)
}

const SMALL: f32 = 6.;
const NEAR: f32 = 3.;

/// Adds `more` to `blocks`, dropping what is too small to click and near
/// duplicates within a window: the accessibility name wins over a pixel guess,
/// a window or the screen always stays. Between equally good names the one
/// already in `blocks` stays, so accessibility goes in before pixels.
pub fn merge(blocks: &mut Vec<Block>, more: Vec<Block>) {
    let mut all = std::mem::take(blocks);
    all.extend(
        more.into_iter()
            .filter(|b| b.kind.rank() >= 4 || b.r.w.min(b.r.h) >= SMALL),
    );
    all.sort_by_key(|b| Reverse(b.kind.weight()));
    // Tops within `NEAR` fall in the same or the next band.
    let mut bands: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for b in all {
        let band = (b.r.y / NEAR).floor() as i32;
        let twin = (band - 1..=band + 1)
            .filter_map(|y| bands.get(&(b.z, y)))
            .flatten()
            .find(|&&i| blocks[i].r.covers(b.r, NEAR) && b.r.covers(blocks[i].r, NEAR));
        if let Some(&i) = twin {
            blocks[i].scrolls |= b.scrolls;
        } else {
            bands.entry((b.z, band)).or_default().push(blocks.len());
            blocks.push(b);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::{pt, rect};

    fn b(kind: Kind, r: Rect, z: i32) -> Block {
        Block::new(kind, r, z)
    }

    fn kinds(path: &[Block]) -> Vec<Kind> {
        path.iter().map(|b| b.kind).collect()
    }

    /// A back window with a line, partly under a front window with a panel.
    fn desk() -> Vec<Block> {
        vec![
            b(Kind::Screen, rect(0., 0., 1000., 800.), -1),
            b(Kind::Line, rect(900., 700., 60., 20.), -1),
            b(Kind::Window, rect(0., 0., 500., 500.), 1),
            b(Kind::Line, rect(300., 100., 180., 20.), 1),
            b(Kind::Window, rect(400., 0., 500., 750.), 2),
            b(Kind::Panel, rect(410., 90., 100., 100.), 2),
            b(Kind::Line, rect(850., 690., 100., 30.), 2),
        ]
    }

    #[test]
    fn path_shows_only_the_front_window() {
        let d = desk();
        let at = |x, y| kinds(&path(&d, pt(x, y)));
        assert_eq!(at(350., 110.), [Kind::Line, Kind::Window, Kind::Screen]);
        assert_eq!(at(450., 110.), [Kind::Panel, Kind::Window, Kind::Screen]);
        assert_eq!(at(920., 760.), [Kind::Screen]);
        assert_eq!(at(950., 710.), [Kind::Line, Kind::Screen]);
        assert_eq!(at(890., 710.), [Kind::Line, Kind::Window, Kind::Screen]);
        assert!(path(&d, pt(-5., 0.)).is_empty());
    }

    #[test]
    fn a_full_screen_window_comes_before_the_screen() {
        let r = rect(0., 0., 100., 100.);
        let d = [b(Kind::Screen, r, -1), b(Kind::Window, r, 0)];
        assert_eq!(kinds(&path(&d, pt(5., 5.))), [Kind::Window, Kind::Screen]);
    }

    #[test]
    fn level_holds_then_goes_by_rank() {
        let p = path(&desk(), pt(450., 110.));
        assert_eq!(level(&p, 0, None), 0);
        assert_eq!(level(&p, 3, None), 1);
        assert_eq!(level(&p, 5, None), 2);
        assert_eq!(level(&p, 0, Some(&p[1])), 1);
        assert_eq!(level(&p, 4, Some(&desk()[1])), 1);
        assert_eq!(level(&p[..1], 5, None), 0);
        assert_eq!(level(&[], 1, None), 0);
    }

    #[test]
    fn levels_that_look_the_same_are_one() {
        let p = [
            b(Kind::Line, rect(100., 100., 300., 17.), 1),
            b(Kind::Paragraph, rect(98., 96., 320., 70.), 1),
            b(Kind::Group, rect(90., 90., 340., 80.), 1),
            b(Kind::List, rect(90., 90., 700., 400.), 1),
            b(Kind::Group, rect(80., 80., 720., 420.), 1),
            b(Kind::Group, rect(5., 60., 990., 735.), 1),
            b(Kind::Body, rect(0., 50., 1000., 750.), 1),
            b(Kind::Window, rect(0., 0., 1000., 800.), 1),
            b(Kind::Screen, rect(0., 0., 1000., 800.), -1),
        ];
        assert_eq!(
            kinds(&thin(&p, None)),
            [
                Kind::Line,
                Kind::Paragraph,
                Kind::List,
                Kind::Body,
                Kind::Window,
                Kind::Screen
            ]
        );
        let mine = thin(&p, Some(&p[4]));
        assert!(mine.contains(&p[4]) && !mine.contains(&p[3]));
    }

    #[test]
    fn a_step_always_leads_to_what_is_around() {
        // Side by side, but both under the pointer's place by a hair.
        let p = [
            b(Kind::Row, rect(0., 0., 200., 30.), 1),
            b(Kind::Paragraph, rect(150., 0., 600., 40.), 1),
            b(Kind::Group, rect(0., 0., 760., 200.), 1),
        ];
        assert_eq!(kinds(&thin(&p, None)), [Kind::Row, Kind::Group]);
    }

    /// Steps made by events of `by` points, `gap` ms apart.
    fn steps(wheel: &mut Wheel, first: f32, by: f32, gap: u64, n: u64) -> isize {
        let from = Instant::now() + Duration::from_secs(1);
        let last = wheel.last.map_or(from, |t| t + Duration::from_secs(1));
        (0..n)
            .map(|i| wheel.turn(by, first, last + Duration::from_millis(gap * i)))
            .sum()
    }

    #[test]
    fn a_notch_or_a_push_is_one_step() {
        let mut w = Wheel::default();
        assert_eq!(steps(&mut w, 0., 6., 90, 5), 5, "small notches count too");
        assert_eq!(steps(&mut w, 0., 90., 60, 3), 3, "and large ones not twice");
        assert_eq!(steps(&mut w, 0., 8., 8, 14), 1, "a notch made smooth");
        assert_eq!(steps(&mut w, 15., 2., 8, 5), 0, "fingers just put down");
        assert_eq!(steps(&mut w, 15., 9., 8, 11), 1, "a push");
        assert_eq!(steps(&mut w, 15., 10., 8, 30), 3, "a long one");
        assert_eq!(steps(&mut w, 15., 1., 60, 32), 2, "a slow one");
        let now = Instant::now() + Duration::from_secs(99);
        assert_eq!(w.turn(30., 15., now), 1);
        let at_once = now + Duration::from_millis(8);
        assert_eq!(w.turn(-30., 15., at_once), -1, "and back without a pause");
    }

    #[test]
    fn merge_keeps_the_better_name_either_way_round() {
        let r = rect(100., 100., 200., 40.);
        let ax = b(Kind::Title, r.shift(2., -2.), 1);
        let px = b(Kind::Line, r, 1);
        for (first, then) in [(&ax, &px), (&px, &ax)] {
            let mut all = vec![first.clone()];
            merge(&mut all, vec![then.clone()]);
            assert_eq!(all, std::slice::from_ref(&ax));
        }
    }

    #[test]
    fn merge_drops_small_and_near_blocks_only() {
        let r = rect(100., 100., 200., 40.);
        let mut all = vec![];
        merge(
            &mut all,
            vec![
                b(Kind::Panel, r, 1),
                b(Kind::Panel, r.shift(0., 3.), 1),
                b(Kind::Panel, r.shift(0., 4.), 1),
                b(Kind::Panel, r, 2),
                b(Kind::Line, rect(0., 0., 80., 5.), 1),
                b(Kind::Window, rect(0., 0., 4., 4.), 3),
            ],
        );
        let got: Vec<_> = all.iter().map(|b| (b.kind, b.r.y, b.z)).collect();
        assert_eq!(
            got,
            [
                (Kind::Window, 0., 3),
                (Kind::Panel, 100., 1),
                (Kind::Panel, 104., 1),
                (Kind::Panel, 100., 2),
            ]
        );
    }

    #[test]
    fn a_window_takes_over_the_scrolling_of_a_body_as_large_as_itself() {
        let r = rect(0., 0., 300., 300.);
        let mut all = vec![b(Kind::Window, r, 1)];
        let body = Block {
            scrolls: true,
            ..b(Kind::Body, r.grow(-1., -1.), 1)
        };
        merge(&mut all, vec![body]);
        assert_eq!(kinds(&all), [Kind::Window]);
        assert!(all[0].scrolls);
    }
}
