//! Picking what to capture. Every display is frozen under a window of its own;
//! a click takes the block under the pointer, a drag takes an area, and the
//! capture happens at once.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    anchored, canvas, div, point, prelude::*, px, App, Bounds, Context, CursorStyle, FocusHandle,
    Global, HitboxBehavior, KeyDownEvent, Keystroke, ModifiersChangedEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollWheelEvent, SharedString,
    Window, WindowHandle,
};
use mccore::blocks::{level, merge, path, thin, Block, Kind, Wheel};
use mccore::color::Format;
use mccore::detect;
use mccore::geom::{pt, rect, Pt, Rect};
use mccore::keys::{unshifted, Act, Scope};
use mccore::library;
use mccore::mac::screen::{Display, Shot};
use mccore::mac::{ax, windows};
use mccore::settings::Unit;

use crate::app::{self, How, Key, Pick};
use crate::icons::{icon, Icon};
use crate::picture::Picture;
use crate::theme::*;
use crate::widgets::*;
use crate::{countdown, eyes, frame, loupe, native, recording, scrolling, start};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Image,
    Text,
    Record,
    Scroll,
    Color,
}

pub const MODES: [(Mode, &str, Icon, Act); 5] = [
    (Mode::Image, "이미지", Icon::Image, Act::Image),
    (Mode::Text, "텍스트", Icon::Text, Act::Text),
    (Mode::Record, "녹화", Icon::Record, Act::Record),
    (Mode::Scroll, "스크롤", Icon::Scroll, Act::Scroll),
    (Mode::Color, "색상", Icon::Color, Act::Color),
];

impl Mode {
    /// Recording and scrolling show the live screen, the others a frozen one.
    fn frozen(self) -> bool {
        !matches!(self, Mode::Record | Mode::Scroll)
    }
}

/// The overlay as a whole: one window per display, one mode.
struct Taking {
    turn: u32,
    mode: Mode,
    /// Seconds to wait after picking.
    delay: u32,
    windows: Vec<WindowHandle<Overlay>>,
}

impl Global for Taking {}

fn active(cx: &App) -> bool {
    cx.try_global::<Taking>()
        .is_some_and(|t| !t.windows.is_empty())
}

pub fn open(mode: Mode, cx: &mut App) {
    if recording::busy(cx) || scrolling::busy(cx) {
        return;
    }
    if !eyes::allowed() {
        return start::open(cx);
    }
    if active(cx) {
        return set_mode(mode, cx);
    }
    let pressed = Instant::now();
    // Our own card and menu should not be in the picture.
    let hid = app::close(&Key::Menu, cx) | app::close(&Key::Card, cx);
    let turn = cx.try_global::<Taking>().map_or(0, |t| t.turn) + 1;
    cx.set_global(Taking {
        turn,
        mode,
        delay: 0,
        windows: Vec::new(),
    });
    let at = native::pointer();
    for display in eyes::displays() {
        let work = cx.background_executor().spawn(async move {
            if hid {
                std::thread::sleep(Duration::from_millis(40));
            }
            let blocks = windows::blocks(&eyes::windows(), display.r);
            let shot = eyes::shoot(&display, None, false)?;
            let pixels = shot.native()?;
            Ok::<_, String>((shot, Arc::new(Picture::new(pixels)), blocks))
        });
        cx.spawn(async move |cx| {
            let ready = work.await;
            let _ = cx.update(|cx| {
                if cx.try_global::<Taking>().is_none_or(|t| t.turn != turn) {
                    return;
                }
                match ready {
                    Ok((shot, picture, blocks)) => {
                        show(display, shot, picture, blocks, display.r.contains(at), cx);
                        if cfg!(debug_assertions) {
                            app::log("overlay", format!("{:?}", pressed.elapsed()));
                        }
                    }
                    Err(err) => app::failed("화면을 캡처하지 못했습니다", &err, cx),
                }
            });
        })
        .detach();
    }
}

fn show(
    display: Display,
    shot: Shot,
    picture: Arc<Picture>,
    blocks: Vec<Block>,
    front: bool,
    cx: &mut App,
) {
    let opened = app::open_pop(display.r, front, cx, move |window, cx| {
        native::cover(window, display.r, false);
        // The frozen picture is in the display's own colors already.
        native::color_raw(window);
        Overlay::new(display, shot, picture, blocks, window, cx)
    });
    if let Some(window) = opened {
        cx.global_mut::<Taking>().windows.push(window);
    }
}

pub fn close(cx: &mut App) {
    let Some(taking) = cx.try_global::<Taking>() else {
        return;
    };
    for window in taking.windows.clone() {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
    let taking = cx.global_mut::<Taking>();
    taking.windows.clear();
    taking.turn += 1;
}

fn set_mode(mode: Mode, cx: &mut App) {
    cx.global_mut::<Taking>().mode = mode;
    each(cx, |o, cx| o.mode_changed(mode, cx));
}

fn each(cx: &mut App, f: impl Fn(&mut Overlay, &mut Context<Overlay>)) {
    for window in cx.global::<Taking>().windows.clone() {
        let _ = window.update(cx, |o, _, cx| {
            f(o, cx);
            cx.notify();
        });
    }
}

struct Drag {
    from: Pt,
    area: Option<Rect>,
}

pub struct Overlay {
    display: Display,
    /// The display in its own coordinates.
    screen: Rect,
    shot: Shot,
    picture: Arc<Picture>,
    blocks: Vec<Block>,
    focus: FocusHandle,
    mode: Mode,

    pointer: Pt,
    /// The pointer is on this display.
    here: bool,
    path: Vec<Block>,
    up: usize,
    /// The unit chosen with the wheel carries over to other places: by kind,
    /// so moving from a paragraph to a title does not jump to the window.
    rank: u8,
    held: Option<Block>,
    drag: Option<Drag>,
    /// Blocks joined while ⇧ is held, taken when it is let go.
    joined: Option<Rect>,
    /// Picked for recording, waiting for the start.
    ready: Option<Pick>,
    wheel: Wheel,

    /// What is drawn right now, on its way to where it should be.
    view: Option<(Rect, f32)>,
    dim: f32,
    marks: f32,
    drawn: Instant,
    /// The magnifier's picture, a new one for every place.
    glass: Option<Arc<Picture>>,
}

impl Overlay {
    fn new(
        display: Display,
        shot: Shot,
        picture: Arc<Picture>,
        blocks: Vec<Block>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let mode = cx.global::<Taking>().mode;
        let at = native::pointer();
        let mut overlay = Overlay {
            display,
            screen: rect(0., 0., display.r.w, display.r.h),
            shot,
            picture,
            blocks,
            focus,
            mode,
            pointer: pt(at.x - display.r.x, at.y - display.r.y),
            here: display.r.contains(at),
            path: Vec::new(),
            up: 0,
            rank: 0,
            held: None,
            drag: None,
            joined: None,
            ready: None,
            wheel: Wheel::default(),
            view: None,
            dim: 0.,
            marks: 0.,
            drawn: Instant::now(),
            glass: None,
        };
        overlay.mode_changed(mode, cx);
        overlay.find_blocks(cx);
        overlay
    }

    /// Windows are there from the start. What their pixels show follows about
    /// 10 ms later, text on pictures after that, and last the names and the
    /// nesting the accessibility tree knows, when it is allowed.
    fn find_blocks(&self, cx: &mut Context<Self>) {
        let (picture, k) = (self.picture.clone(), self.display.k);
        let windows: Vec<Block> = self
            .blocks
            .iter()
            .filter(|b| matches!(b.kind, Kind::Window | Kind::MenuBar | Kind::Screen))
            .cloned()
            .collect();
        let (p, w) = (picture.clone(), windows.clone());
        let pixels = cx
            .background_executor()
            .spawn(async move { detect::blocks(p.pix(), k, &[], &w) });
        let text = cx.background_executor().spawn(async move {
            let lines = windows::text_lines(picture.pix(), k);
            detect::blocks(picture.pix(), k, &lines, &windows)
        });
        let screen = self.display.r;
        let tree = cx.background_executor().spawn(async move {
            if ax::trusted() {
                let until = Instant::now() + Duration::from_millis(600);
                ax::blocks(&eyes::windows(), screen, until)
            } else {
                Vec::new()
            }
        });
        for found in [pixels, text, tree] {
            cx.spawn(async move |this, cx| {
                let more = found.await;
                let _ = this.update(cx, |o, cx| {
                    merge(&mut o.blocks, more);
                    o.aim();
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn mode_changed(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.held = None;
        self.joined = None;
        self.drag = None;
        self.ready = None;
        // Text starts from a paragraph, a picture from the size in the settings.
        self.rank = match mode {
            Mode::Text => 1,
            Mode::Image if app::settings(cx).unit == Unit::Paragraph => 1,
            _ => 0,
        };
        self.aim();
    }

    /// Finds the block under the pointer.
    fn aim(&mut self) {
        if self.ready.is_some() {
            return;
        }
        self.path = if self.here && self.mode != Mode::Color {
            path(&self.blocks, self.pointer)
        } else {
            Vec::new()
        };
        match self.mode {
            Mode::Record => self.path.retain(|b| b.r.w >= 120. && b.r.h >= 120.),
            Mode::Scroll => {
                let scrolls = self.path.iter().any(|b| b.scrolls);
                // Without the accessibility tree nobody says what scrolls.
                self.path
                    .retain(|b| if scrolls { b.scrolls } else { b.r.h >= 200. });
            }
            _ => {}
        }
        // Areas that scroll differ even when they look the same.
        if self.mode != Mode::Scroll {
            self.path = thin(&self.path, self.held.as_ref());
        }
        self.up = level(&self.path, self.rank, self.held.as_ref());
    }

    fn hot(&self) -> Option<&Block> {
        self.path.get(self.up)
    }

    fn wider(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.path.is_empty() || self.drag.is_some() || self.ready.is_some() {
            return;
        }
        self.up = self.up.saturating_add_signed(by).min(self.path.len() - 1);
        self.held = self.hot().cloned();
        self.rank = self.hot().map_or(0, |b| b.kind.rank());
        cx.notify();
    }

    fn pick_of(&self, b: &Block) -> Pick {
        Pick {
            display: self.display,
            r: b.r.round_out().intersect(self.screen),
            kind: b.kind,
            window: b.window,
            radius: b.radius,
        }
    }

    fn area_pick(&self, r: Rect) -> Pick {
        Pick {
            display: self.display,
            r: r.round_out().intersect(self.screen),
            kind: Kind::Area,
            window: None,
            radius: 0.,
        }
    }

    /// Something was picked. Everything but a recording is taken right now.
    fn take(&mut self, pick: Pick, how: Option<How>, cx: &mut Context<Self>) {
        if pick.r.is_empty() {
            return;
        }
        let mode = self.mode;
        if mode == Mode::Record && how.is_none() {
            self.ready = Some(pick);
            cx.notify();
            return;
        }
        let how = how.unwrap_or_else(|| app::normal(cx));
        let (shot, blocks) = (self.shot.clone(), self.blocks.clone());
        let delay = cx.global::<Taking>().delay;
        cx.defer(move |cx| {
            close(cx);
            match mode {
                Mode::Scroll => scrolling::start(pick, cx),
                Mode::Text => {
                    app::capture(library::Kind::Text, pick, Some(shot), blocks, How::Copy, cx)
                }
                _ if delay > 0 => countdown::start(pick, delay, cx, move |pick, cx| {
                    app::capture(library::Kind::Image, pick, None, Vec::new(), how, cx)
                }),
                _ => {
                    if how == How::Copy {
                        frame::open(&pick.display, pick.r, pick.radius, frame::Look::Flash, cx);
                    }
                    app::capture(library::Kind::Image, pick, Some(shot), blocks, how, cx)
                }
            }
        });
    }

    fn record(&mut self, cx: &mut Context<Self>) {
        let Some(pick) = self.ready.take() else {
            return;
        };
        cx.defer(move |cx| {
            close(cx);
            if app::settings(cx).lead {
                countdown::start(pick, 3, cx, recording::start);
            } else {
                recording::start(pick, cx);
            }
        });
    }

    fn color(&self) -> Option<u32> {
        let p = self.picture.pix();
        if p.w == 0 || p.h == 0 {
            return None;
        }
        let at = |v: f32, max: u32| ((v * self.display.k) as u32).min(max - 1);
        let (x, y) = (at(self.pointer.x, p.w), at(self.pointer.y, p.h));
        // Read back in sRGB, which is what a color code means.
        let [b, g, r, _] = self
            .shot
            .srgb(x, y, 1, 1)
            .ok()?
            .data
            .get(..4)?
            .try_into()
            .ok()?;
        Some(u32::from_be_bytes([0, r, g, b]))
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        if self.ready.take().is_some() || self.joined.take().is_some() {
            self.aim();
            cx.notify();
        } else {
            cx.defer(close);
        }
    }

    // ── Input ────────────────────────────────────────

    fn moved(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let (x, y): (f32, f32) = (e.position.x.into(), e.position.y.into());
        self.pointer = pt(x.clamp(0., self.screen.w), y.clamp(0., self.screen.h));
        if !self.here {
            let me = cx.entity_id();
            self.here = true;
            let others = cx.global::<Taking>().windows.clone();
            cx.defer(move |cx| {
                for w in others {
                    let _ = w.update(cx, |o, window, cx| {
                        if cx.entity_id() == me {
                            window.activate_window();
                        } else if o.here {
                            o.here = false;
                            o.aim();
                            cx.notify();
                        }
                    });
                }
            });
        }
        let free = !matches!(self.mode, Mode::Scroll | Mode::Color);
        if let Some(drag) = self.drag.as_mut().filter(|_| free) {
            if drag.area.is_some() || drag.from.dist(self.pointer) >= 4. {
                drag.area = Some(Rect::span(drag.from, self.pointer).intersect(self.screen));
            }
        } else {
            self.aim();
        }
        cx.notify();
    }

    fn pressed(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.pointer = pt(e.position.x.into(), e.position.y.into());
        self.here = true;
        self.ready = None;
        self.aim();
        self.drag = Some(Drag {
            from: self.pointer,
            area: None,
        });
        cx.notify();
    }

    fn released(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        cx.notify();
        if let Some(r) = drag.area {
            if r.w > 5. && r.h > 5. {
                let pick = self.area_pick(r);
                self.take(pick, None, cx);
            }
            return;
        }
        if self.mode == Mode::Color {
            let (color, at) = (self.color(), self.display.r);
            let place = rect(at.x + self.pointer.x, at.y + self.pointer.y, 1., 1.);
            cx.defer(move |cx| {
                close(cx);
                if let Some(color) = color {
                    app::take_color(color, place, cx);
                }
            });
            return;
        }
        let Some(hot) = self.hot().cloned() else {
            return;
        };
        if e.modifiers.shift && matches!(self.mode, Mode::Image | Mode::Text) {
            self.joined = Some(self.joined.map_or(hot.r, |r| r.union(hot.r)));
            return;
        }
        let pick = self.pick_of(&hot);
        self.take(pick, None, cx);
    }

    fn modifiers(&mut self, e: &ModifiersChangedEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.modifiers.shift {
            return;
        }
        if let Some(r) = self.joined.take() {
            let pick = self.area_pick(r);
            self.take(pick, None, cx);
        }
    }

    fn wheel(&mut self, e: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let step = native::turn(&mut self.wheel, e);
        if step != 0 {
            self.wider(-step, cx);
        }
    }

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = pressed(&e.keystroke);
        cx.stop_propagation();
        if self.ready.is_some() {
            match key.as_str() {
                "escape" => self.back(cx),
                "enter" => self.record(cx),
                _ => {}
            }
            return;
        }
        let mode = key
            .parse::<usize>()
            .ok()
            .and_then(|n| MODES.get(n.wrapping_sub(1)));
        if let Some((mode, ..)) = mode {
            let mode = *mode;
            cx.defer(move |cx| set_mode(mode, cx));
            return;
        }
        let how = match key.as_str() {
            "escape" => return self.back(cx),
            "enter" => None,
            "cmd-c" => Some(How::Copy),
            _ => match app::settings(cx).keys.find(Scope::Taking, &key) {
                Some(Act::Wider) => return self.wider(1, cx),
                Some(Act::Narrower) => return self.wider(-1, cx),
                Some(Act::Timer) => return self.timer(cx),
                Some(Act::ToEditor) => Some(How::Edit),
                Some(Act::ToPin) => Some(How::Pin),
                Some(Act::ToFile) => Some(How::File),
                _ => return,
            },
        };
        if how.is_some() && self.mode != Mode::Image {
            return;
        }
        if let Some(hot) = self.hot().cloned() {
            let pick = self.pick_of(&hot);
            self.take(pick, how, cx);
        }
    }

    fn timer(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Image {
            return;
        }
        cx.defer(|cx| {
            let taking = cx.global_mut::<Taking>();
            taking.delay = match taking.delay {
                0 => 3,
                3 => 5,
                5 => 10,
                _ => 0,
            };
            each(cx, |_, _| {});
        });
    }

    // ── Drawing ──────────────────────────────────────

    /// Moves the drawn frame toward the picked one, only as long as they
    /// differ: a still overlay draws nothing.
    fn animate(&mut self, window: &mut Window) {
        let dt = self.drawn.elapsed().as_secs_f32().clamp(0.004, 0.032);
        self.drawn = Instant::now();
        let mut busy = false;
        let mut go = |v: &mut f32, to: f32, secs: f32, near: f32| {
            let d = to - *v;
            if d.abs() < near {
                *v = to;
            } else {
                *v += d * (1. - (-dt / secs).exp());
                busy = true;
            }
        };
        let dragged = self.drag.as_ref().and_then(|d| d.area);
        let picked = self.ready.as_ref().map(|p| (p.r, p.radius));
        let to = dragged
            .or(self.joined)
            .map(|r| (r, 0.))
            .or(picked)
            .or_else(|| {
                self.hot().map(|b| {
                    let r = if b.window.is_some() { b.radius } else { 6. };
                    (b.r, r)
                })
            });
        match (to, &mut self.view) {
            (Some(to), Some((r, q))) if dragged.is_none() => {
                for (v, to) in [
                    (&mut r.x, to.0.x),
                    (&mut r.y, to.0.y),
                    (&mut r.w, to.0.w),
                    (&mut r.h, to.0.h),
                    (q, to.1),
                ] {
                    go(v, to, 0.024, 0.4);
                }
            }
            _ => self.view = to,
        }
        let fixed = dragged.is_some() || self.ready.is_some() || self.joined.is_some();
        let dim = match self.mode {
            Mode::Color => 0.,
            _ if fixed => 0.52,
            _ => 0.26,
        };
        go(&mut self.dim, dim, 0.03, 0.01);
        go(
            &mut self.marks,
            if self.ready.is_some() { 1. } else { 0. },
            0.04,
            0.02,
        );
        if busy {
            window.request_animation_frame();
        }
    }

    fn tag(&self, cx: &App) -> Option<(SharedString, Option<u32>, Point<Pixels>, bool)> {
        let at = self.pointer;
        if self.mode == Mode::Color {
            let color = self.color().filter(|_| self.here)?;
            let text = app::settings(cx).color.write(color);
            let l = loupe::place(at, self.screen);
            return Some((
                text.into(),
                Some(color),
                point(px(l.x), px(l.bottom() + 6.)),
                false,
            ));
        }
        let size = |r: Rect| format!("{} × {}", r.w.round(), r.h.round());
        if let Some(r) = self.drag.as_ref().and_then(|d| d.area) {
            let l = loupe::place(at, self.screen);
            return Some((
                size(r).into(),
                None,
                point(px(l.x), px(l.bottom() + 6.)),
                false,
            ));
        }
        if let Some(p) = &self.ready {
            let y = if p.r.y >= 40. {
                p.r.y - 32.
            } else {
                p.r.y + 10.
            };
            let text = format!("{} {}", p.kind.label(), size(p.r));
            return Some((text.into(), None, point(px(p.r.x + 10.), px(y)), true));
        }
        let (kind, r) = match self.joined {
            Some(r) => (Kind::Area, r),
            None => self.hot().map(|b| (b.kind, b.r))?,
        };
        let y = if at.y + 50. > self.screen.h {
            at.y - 34.
        } else {
            at.y + 20.
        };
        let text = format!("{} {}", kind.label(), size(r));
        Some((text.into(), None, point(px(at.x + 14.), px(y)), false))
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let hints: &[(&str, &str)] = match self.mode {
            Mode::Color => &[("클릭", "색상 복사")],
            Mode::Scroll => &[("클릭", "스크롤할 영역 선택")],
            Mode::Record => &[("클릭", "블록 선택"), ("드래그", "영역 선택")],
            _ => &[
                ("클릭", "블록 선택"),
                ("드래그", "영역 선택"),
                ("스크롤", "범위 조절"),
            ],
        };
        let delay = cx.global::<Taking>().delay;
        let modes = MODES
            .iter()
            .enumerate()
            .map(|(i, (m, l, ..))| (*m, SharedString::from(*l), ["1", "2", "3", "4", "5"][i]));
        let format = app::settings(cx).color;
        pop()
            .occlude()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(segments("mode", modes, self.mode, |mode, _, cx| {
                cx.defer(move |cx| set_mode(mode, cx))
            }))
            .when(self.mode == Mode::Image, |d| {
                let on = delay > 0;
                d.child(
                    button("timer", Tone::Plain)
                        .px(px(8.))
                        .gap(px(6.))
                        .text_color(c(if on { FG } else { MUTED }))
                        .child(icon(Icon::Timer, if on { FG } else { MUTED }))
                        .when(on, |d| d.child(format!("{delay}초")))
                        .tooltip(tip("타이머", app::settings(cx).keys.get(Act::Timer)))
                        .on_click(cx.listener(|o, _, _, cx| o.timer(cx))),
                )
            })
            .when(self.mode == Mode::Color, |d| {
                let formats = Format::ALL.map(|f| (f, SharedString::from(f.label()), ""));
                d.child(segments("format", formats, format, |f, _, cx| {
                    app::change(cx, |s| s.color = f);
                    cx.refresh_windows();
                }))
            })
            .child(
                div()
                    .flex()
                    .gap(px(14.))
                    .text_size(px(SMALL))
                    .text_color(c(MUTED))
                    .children(hints.iter().map(|(what, does)| {
                        div()
                            .flex()
                            .gap(px(5.))
                            .child(div().text_color(c(FG)).child(*what))
                            .child(*does)
                    })),
            )
            .child(
                icon_button("close", Icon::Close, Look::Plain)
                    .tooltip(tip("닫기", "escape"))
                    .on_click(cx.listener(|_, _, _, cx| cx.defer(close))),
            )
    }

    fn dock(&self, pick: &Pick, cx: &mut Context<Self>) -> impl IntoElement {
        const SIZE: (f32, f32) = (216., 46.);
        let at = frame::beside(pick.r, SIZE, self.screen);
        let s = app::settings(cx);
        let (sound, mic) = (s.sound, s.mic);
        pop()
            .occlude()
            .absolute()
            .left(px(at.x))
            .top(px(at.y))
            .child(
                row()
                    .child(
                        icon_button("sound", Icon::Sound, Look::On(sound))
                            .tooltip(tip("시스템 소리", ""))
                            .on_click(cx.listener(|_, _, _, cx| {
                                app::change(cx, |s| s.sound = !s.sound);
                                cx.notify();
                            })),
                    )
                    .child(
                        icon_button("mic", Icon::Mic, Look::On(mic))
                            .tooltip(tip("마이크", ""))
                            .on_click(cx.listener(|_, _, _, cx| {
                                recording::toggle_mic(cx);
                                cx.notify();
                            })),
                    )
                    .child(sep())
                    .child(
                        button("record", Tone::Ink)
                            .child(div().size(px(10.)).rounded_full().bg(c(REC)))
                            .child("녹화")
                            .child(key("enter", 0x666666))
                            .on_click(cx.listener(|o, _, _, cx| o.record(cx))),
                    ),
            )
    }
}

/// `alt-1` for a key press, the way `Keys` writes it.
pub fn pressed(k: &Keystroke) -> String {
    let m = k.modifiers;
    // GPUI reports ⇧1 as `!` without the shift.
    let plain = unshifted(&k.key);
    let mut out = String::new();
    for (on, name) in [
        (m.control, "ctrl-"),
        (m.alt, "alt-"),
        (m.shift || plain.is_some(), "shift-"),
        (m.platform, "cmd-"),
    ] {
        if on {
            out.push_str(name);
        }
    }
    out + plain.unwrap_or(&k.key)
}

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.animate(window);
        let dragging = self.drag.as_ref().is_some_and(|d| d.area.is_some());
        let (screen, picture, view) = (self.screen, self.picture.clone(), self.view);
        let (mode, dim, marks, k, at) = (
            self.mode,
            self.dim,
            self.marks,
            self.display.k,
            self.pointer,
        );
        let fixed = dragging || self.ready.is_some();
        let old = self.glass.take();
        if (dragging || mode == Mode::Color) && self.here {
            let px = ((at.x * k) as i32, (at.y * k) as i32);
            self.glass = Some(Arc::new(loupe::magnify(picture.pix(), px)));
        }
        if let Some(old) = old {
            old.forget(window);
        }
        let glass = self.glass.clone();
        let scrolls: Vec<Rect> = if mode == Mode::Scroll {
            self.blocks
                .iter()
                .filter(|b| b.scrolls)
                .map(|b| b.r)
                .collect()
        } else {
            Vec::new()
        };
        let root = cx.entity();
        let paint = canvas(
            |all, window, _| window.insert_hitbox(all, HitboxBehavior::Normal),
            move |all: Bounds<Pixels>, hitbox, window, _| {
                if mode.frozen() {
                    picture.paint(all, px(0.), window);
                }
                frame::dim(screen, view, dim, window);
                for r in &scrolls {
                    frame::ring(*r, 6., -1., 1.5, alpha(GUIDE, 0.7), window);
                }
                if let Some((r, q)) = view {
                    if fixed {
                        frame::border(r, q, GUIDE, screen, window);
                        frame::marks(r, 0xffffff, marks, window);
                    } else {
                        frame::outline(r, q, 1., window);
                    }
                }
                if let Some(glass) = &glass {
                    loupe::paint(glass, loupe::place(at, screen), window);
                }
                // On the window, so a drag goes on past the edge of the display.
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    let over = hitbox.is_hovered(window);
                    if phase.bubble() && (over || root.read(cx).drag.is_some()) {
                        root.update(cx, |o, cx| o.moved(e, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full();
        let tag = self.tag(cx).map(|(text, swatch, at, quiet)| {
            anchored()
                .position(at)
                .snap_to_window_with_margin(px(6.))
                .child(label(text, swatch, quiet))
        });
        base(div())
            .id("overlay")
            .size_full()
            .track_focus(&self.focus)
            .cursor(CursorStyle::Crosshair)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::released))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::released))
            .on_mouse_down(MouseButton::Right, cx.listener(|o, _, _, cx| o.back(cx)))
            .on_scroll_wheel(cx.listener(Self::wheel))
            .on_key_down(cx.listener(Self::key))
            .on_modifiers_changed(cx.listener(Self::modifiers))
            .child(paint)
            .when(!dragging && self.ready.is_none() && self.here, |d| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(24.))
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(self.bar(cx)),
                )
            })
            .when_some(self.ready.clone(), |d, pick| d.child(self.dock(&pick, cx)))
            .children(tag)
    }
}

/// For the tests: what is under the pointer now.
#[cfg(debug_assertions)]
pub fn describe(cx: &App) -> String {
    let Some(taking) = cx.try_global::<Taking>() else {
        return "closed".into();
    };
    let windows = taking.windows.iter().filter_map(|w| w.read(cx).ok());
    windows
        .map(|o| {
            let hot = o.hot().map(|b| (b.kind.label(), b.r));
            format!(
                "{:?} blocks={} hot={hot:?} path={:?} ready={} delay={}",
                o.mode,
                o.blocks.len(),
                o.path.iter().map(|b| b.kind.label()).collect::<Vec<_>>(),
                o.ready.is_some(),
                taking.delay
            )
        })
        .collect::<Vec<_>>()
        .join(" | ")
}
