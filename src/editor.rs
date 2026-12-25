//! The window that edits a captured picture: annotations, crop, backdrop and
//! the text in it. The same rule as on the screen: a click takes a block, a
//! drag takes an area.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    anchored, canvas, div, point, prelude::*, px, App, Bounds, Context, CursorStyle, Entity,
    FocusHandle, FontWeight, HitboxBehavior, KeyDownEvent, KeyUpEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta, ScrollWheelEvent, Subscription, Task,
    Window,
};
use mccore::bitmap::Bitmap;
use mccore::blocks::{level, merge, path, thin, Block, Kind, Wheel};
use mccore::detect;
use mccore::doc::{
    self, text_box, text_size, Backdrop, Doc, Fill, Form, Label, Op, Shape, Style, Tool,
};
use mccore::geom::{pt, rect, Pt, Rect};
use mccore::keys::{Act, Scope};
use mccore::library::Item;
use mccore::mac::{draw, picture as pic, system};
use mccore::patch;
use mccore::text::{prose, within, wraps, Line};
use mccore::time::now_ms;
use objc2_app_kit::NSWindow;

use crate::app::{self, Key, Model};
use crate::icons::{icon, Icon};
use crate::input::{InputEvent, TextInput};
use crate::overlay::pressed;
use crate::paint::{self, Map};
use crate::picture::Picture;
use crate::theme::*;
use crate::widgets::*;
use crate::{frame, loupe, native, pin};

/// Room around the picture in the stage, and above it for the style bar.
const MARGIN: f32 = 36.;
const TOP: f32 = 64.;
/// The thickest line.
const THICK: f32 = 20.;
/// How much of the picture stays in sight, however far it is moved.
const KEEP: f32 = 80.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Pick,
    /// Moves the picture in the window.
    Hand,
    Draw(Tool),
    /// Reads a color.
    Drop,
}

const TOOLS: [&[(Mode, Icon, Act)]; 4] = [
    &[
        (Mode::Pick, Icon::Pick, Act::Pick),
        (Mode::Hand, Icon::Hand, Act::Hand),
    ],
    &[
        (Mode::Draw(Tool::Rect), Icon::Rect, Act::Rect),
        (Mode::Draw(Tool::Oval), Icon::Oval, Act::Oval),
        (Mode::Draw(Tool::Arrow), Icon::Arrow, Act::Arrow),
        (Mode::Draw(Tool::Pen), Icon::Pen, Act::Pen),
        (Mode::Draw(Tool::Text), Icon::Type, Act::Type),
        (Mode::Draw(Tool::Number), Icon::Number, Act::Number),
    ],
    &[
        (Mode::Draw(Tool::Mark), Icon::Mark, Act::Mark),
        (Mode::Draw(Tool::Spot), Icon::Spot, Act::Spot),
        (Mode::Draw(Tool::Blur), Icon::Blur, Act::Blur),
    ],
    &[
        (Mode::Draw(Tool::Rule), Icon::Rule, Act::Rule),
        (Mode::Drop, Icon::Color, Act::Drop),
    ],
];

fn name(act: Act) -> &'static str {
    mccore::keys::ENTRIES
        .iter()
        .find(|e| e.act == act)
        .map_or("", |e| e.label)
}

impl Mode {
    /// Tools that a click puts on the block under the pointer.
    fn snaps(self) -> bool {
        matches!(
            self,
            Mode::Draw(Tool::Rect | Tool::Oval | Tool::Mark | Tool::Spot | Tool::Blur)
        )
    }

    fn hint(self) -> &'static str {
        match self {
            Mode::Pick => "블록을 클릭하거나 드래그해서 자를 영역을 선택합니다",
            Mode::Hand => "드래그해서 이미지를 이동합니다",
            Mode::Drop => "클릭하면 색상 코드를 복사합니다",
            Mode::Draw(Tool::Rule) => "클릭하면 짧은 쪽, ⇧클릭하면 긴 쪽 거리를 표시합니다",
            Mode::Draw(Tool::Text) => "클릭한 곳에 텍스트를 입력합니다",
            Mode::Draw(Tool::Number) => "클릭하면 번호를 붙이고, 드래그하면 화살표도 함께 그립니다",
            Mode::Draw(Tool::Arrow | Tool::Pen) => "드래그해서 그립니다",
            Mode::Draw(Tool::Blur) => "블록을 클릭하거나 드래그해서 흐리게 합니다",
            Mode::Draw(_) => "블록을 클릭하거나 드래그해서 표시합니다",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Backdrop,
    Read,
}

enum Grab {
    /// A new area to crop.
    Area,
    New(Vec<Pt>),
    Move(Shape),
    Stretch(usize, Shape),
}

struct Drag {
    from: Pt,
    grab: Grab,
    /// The document when the button went down; one drag is one undo step.
    before: Doc,
    moved: bool,
    /// There was an area; a click takes it away instead of picking a new one.
    had_area: bool,
}

struct Writing {
    at: Pt,
    /// The text that is being changed, when it is not a new one.
    old: Option<usize>,
    input: Entity<TextInput>,
    _events: Subscription,
    _blur: Subscription,
}

/// A highlighter or blur is made from the pixels once and kept while it is
/// shown.
type Cover = (Tool, [u32; 4], [u32; 3]);

pub struct Editor {
    id: String,
    model: Entity<Model>,
    focus: FocusHandle,
    /// Points of the whole picture, pixels per point, corner radius.
    full: Rect,
    k: f32,
    radius: f32,
    picture: Option<Arc<Picture>>,
    /// The picture cut to the crop, and that crop.
    shown: Option<(Rect, Arc<Picture>)>,
    covers: HashMap<Cover, Arc<Picture>>,
    blocks: Vec<Block>,
    lines: Vec<Line>,
    /// `lines` is known, not still being read.
    read: bool,

    doc: Doc,
    past: Vec<Doc>,
    next: Vec<Doc>,

    mode: Mode,
    /// The tool to go back to when the key of the hand is let go, and whether
    /// it was held or the picture moved: a short press keeps the hand.
    lent: Option<(Mode, bool)>,
    ink: u32,
    marker: u32,
    size: f32,
    blur: f32,
    style: Style,
    selected: Option<usize>,
    area: Option<Rect>,
    /// The pointer in the picture's points, while it is over the picture.
    pointer: Option<Pt>,
    path: Vec<Block>,
    up: usize,
    rank: u8,
    held: Option<Block>,
    ghost: Option<Shape>,
    drag: Option<Drag>,
    writing: Option<Writing>,
    glass: Option<Arc<Picture>>,

    side: Option<Side>,
    /// The document when a slider was grabbed.
    sliding: Option<Doc>,
    toast: Toast,

    stage: Rect,
    zoom: f32,
    /// The zoom follows the window until it is changed by hand.
    fitted: bool,
    /// How far the picture is moved from the middle, up and to the left.
    scroll: Pt,
    /// Where the pointer took hold of the picture to move it, and `scroll` then.
    pan: Option<(Point<Pixels>, Pt)>,
    wheel: Wheel,
    _watch: Subscription,
}

pub fn open(id: &str, cx: &mut App) {
    let model = app::model(cx);
    let Some(item) = model.read(cx).library.get(id).cloned() else {
        return;
    };
    let picture = app::picture(id, cx);
    let (w, h) = item.doc.size();
    let size = ((w + 160.).clamp(940., 1240.), (h + 200.).clamp(580., 820.));
    let key = Key::Editor(id.into());
    app::open_window(
        key,
        "편집",
        size,
        Some((940., 480.)),
        cx,
        move |window, cx| Editor::new(item, model, picture, window, cx),
    );
}

impl Editor {
    fn new(
        item: Item,
        model: Entity<Model>,
        picture: Task<Result<Arc<Picture>, String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let s = app::settings(cx);
        let (ink, marker, size, blur, style) = (s.ink, s.marker, s.thick, s.blur, s.style);
        let again = !item.read && now_ms() - item.at > 60_000;
        cx.spawn(async move |this, cx| match picture.await {
            Ok(picture) => {
                let _ = this.update(cx, |e, cx| {
                    e.find_blocks(&picture, cx);
                    // Quitting right after a capture can leave its text unread.
                    if again {
                        app::read_text(e.id.clone(), picture.clone(), cx);
                    }
                    e.picture = Some(picture);
                    cx.notify();
                });
            }
            Err(err) => {
                let _ = cx.update(|cx| app::failed("캡처를 열지 못했습니다", &err, cx));
            }
        })
        .detach();
        let id = item.id.clone();
        // The text of a fresh capture arrives a moment after the window.
        let watch = cx.observe(&model, move |e: &mut Self, model, cx| {
            if let Some(item) = model.read(cx).library.get(&id) {
                if item.read && !e.read {
                    e.read = true;
                    e.lines = item.lines.clone();
                    if let Some(picture) = e.picture.clone() {
                        e.find_blocks(&picture, cx);
                    }
                    cx.notify();
                }
            }
        });
        cx.on_release(|e, cx| {
            if let Some(picture) = &e.picture {
                app::refresh(&e.id, picture.clone(), cx);
            }
        })
        .detach();
        Editor {
            id: item.id,
            model,
            focus,
            full: rect(0., 0., item.place.w, item.place.h),
            k: item.k,
            radius: item.radius,
            picture: None,
            shown: None,
            covers: HashMap::new(),
            blocks: item.blocks,
            lines: item.lines,
            read: item.read,
            doc: item.doc,
            past: Vec::new(),
            next: Vec::new(),
            mode: Mode::Pick,
            lent: None,
            ink,
            marker,
            size,
            blur,
            style,
            selected: None,
            area: None,
            pointer: None,
            path: Vec::new(),
            up: 0,
            rank: 0,
            held: None,
            ghost: None,
            drag: None,
            writing: None,
            glass: None,
            side: None,
            sliding: None,
            toast: Toast::default(),
            stage: Rect::default(),
            zoom: 1.,
            fitted: true,
            scroll: pt(0., 0.),
            pan: None,
            wheel: Wheel::default(),
            _watch: watch,
        }
    }

    /// Blocks found on the screen, plus what the recognized text and the
    /// pixels of the picture itself show.
    fn find_blocks(&self, picture: &Arc<Picture>, cx: &mut Context<Self>) {
        let picture = picture.clone();
        let lines: Vec<Rect> = self.lines.iter().map(|l| l.r).collect();
        let (k, whole) = (self.k, Block::new(Kind::Window, self.full, -1));
        let known = self.blocks.clone();
        let work = cx.background_executor().spawn(async move {
            let mut blocks = known;
            // Windows inside the picture keep what lies behind them apart.
            let mut windows = vec![whole];
            windows.extend(blocks.iter().filter(|b| b.kind == Kind::Window).cloned());
            merge(
                &mut blocks,
                detect::blocks(picture.pix(), k, &lines, &windows),
            );
            blocks
        });
        cx.spawn(async move |this, cx| {
            let blocks = work.await;
            let _ = this.update(cx, |e, _| e.blocks = blocks);
        })
        .detach();
    }

    // ── The document ─────────────────────────────────

    /// Keeps the document in the library after every step.
    fn keep(&mut self, cx: &mut Context<Self>) {
        let (id, doc) = (self.id.clone(), self.doc.clone());
        self.model.update(cx, |m, cx| {
            if let Err(err) = m.library.update(&id, |i| i.doc = doc) {
                app::log("edit not saved", err);
            }
            cx.notify();
        });
        cx.notify();
    }

    fn put(&mut self, doc: Doc, cx: &mut Context<Self>) {
        self.past.push(std::mem::replace(&mut self.doc, doc));
        self.next.clear();
        self.keep(cx);
    }

    fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        let (from, to) = if back {
            (&mut self.past, &mut self.next)
        } else {
            (&mut self.next, &mut self.past)
        };
        if let Some(doc) = from.pop() {
            to.push(std::mem::replace(&mut self.doc, doc));
            self.selected = None;
            self.area = None;
            self.keep(cx);
        }
    }

    /// The new shape stays selected, so its color and width can be changed at
    /// once. A stroke of the pen does not: the next one often starts on it.
    fn add(&mut self, shape: Shape, cx: &mut Context<Self>) {
        self.ghost = None;
        self.selected = (shape.tool != Tool::Pen).then_some(self.doc.shapes.len());
        let mut doc = self.doc.clone();
        doc.shapes.push(shape);
        self.put(doc, cx);
    }

    fn shape(&self, tool: Tool, form: Form) -> Shape {
        Shape {
            tool,
            form,
            color: self.color(),
            size: if tool == Tool::Blur {
                self.blur
            } else {
                self.size
            },
            style: self.style,
            tail: None,
            wide: None,
            seed: now_ms() as u32,
        }
    }

    /// The next one.
    fn number(&self) -> u32 {
        let there = self.doc.shapes.iter().filter(|s| s.tool == Tool::Number);
        there.count() as u32 + 1
    }

    fn color(&self) -> u32 {
        if self.mode == Mode::Draw(Tool::Mark) {
            self.marker
        } else {
            self.ink
        }
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        (self.mode, self.lent) = (mode, None);
        // Moving the picture leaves what is picked on it alone.
        if mode != Mode::Hand {
            self.selected = None;
            self.area = None;
        }
        self.ghost = None;
        self.held = None;
        self.rank = 0;
        self.aim();
        cx.notify();
    }

    fn crop(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.area.take() {
            let crop = r.round_out().intersect(self.doc.crop);
            let doc = Doc {
                crop,
                ..self.doc.clone()
            };
            self.fitted = true;
            self.put(doc, cx);
        }
    }

    fn hide(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.area.take() {
            let shape = self.shape(Tool::Blur, Form::Box(r));
            self.add(shape, cx);
        }
    }

    /// The tool whose looks can be chosen: of the selected shape, or the one in
    /// use.
    fn styled(&self) -> Option<Tool> {
        match (
            self.selected.and_then(|i| self.doc.shapes.get(i)),
            self.mode,
        ) {
            (Some(s), _) => Some(s.tool),
            _ if self.writing.is_some() => Some(Tool::Text),
            (None, Mode::Draw(tool)) => Some(tool),
            _ => None,
        }
    }

    /// Changes the selected shape, and keeps what was chosen for the ones to
    /// come.
    fn restyle(&mut self, change: impl FnOnce(&mut Shape), cx: &mut Context<Self>) {
        let mut doc = self.doc.clone();
        if let Some(s) = self.selected.and_then(|i| doc.shapes.get_mut(i)) {
            change(s);
        }
        if doc != self.doc {
            self.put(doc, cx);
        }
        self.remember(cx);
    }

    fn recolor(&mut self, color: u32, cx: &mut Context<Self>) {
        let tool = self.styled();
        if tool == Some(Tool::Mark) {
            self.marker = color;
        } else {
            self.ink = color;
        }
        // Of a spotlight only the line around it has a color, and a width.
        let line = tool == Some(Tool::Spot);
        self.style.line |= line;
        let change = |s: &mut Shape| {
            s.color = color;
            s.style.line |= line;
        };
        self.restyle(change, cx);
    }

    fn thicken(&mut self, size: f32) {
        let tool = self.styled();
        if tool == Some(Tool::Blur) {
            self.blur = size;
        } else {
            self.size = size;
        }
        let line = tool == Some(Tool::Spot);
        self.style.line |= line;
        if let Some(s) = self.selected.and_then(|i| self.doc.shapes.get_mut(i)) {
            s.size = size;
            s.style.line |= line;
        }
    }

    /// The next picture is drawn on with the same looks.
    fn remember(&self, cx: &mut Context<Self>) {
        app::change(cx, |s| {
            (s.ink, s.marker, s.thick) = (self.ink, self.marker, self.size);
            (s.blur, s.style) = (self.blur, self.style);
        });
        cx.notify();
    }

    /// While a slider moves; `put` comes when it is let go.
    fn reframe(&mut self, change: impl FnOnce(&mut Backdrop)) {
        if let Some(b) = &mut self.doc.backdrop {
            change(b);
        }
    }

    fn set_backdrop(&mut self, color: Option<u32>, cx: &mut Context<Self>) {
        let backdrop = color.map(|color| Backdrop {
            color,
            ..self.doc.backdrop.unwrap_or(Backdrop::new(color))
        });
        let doc = Doc {
            backdrop,
            ..self.doc.clone()
        };
        self.fitted = true;
        self.put(doc, cx);
    }

    // ── Pointing ─────────────────────────────────────

    /// The block under the pointer and what the tool would do with it.
    fn aim(&mut self) {
        self.ghost = None;
        let Some(p) = self.pointer.filter(|p| self.doc.crop.contains(*p)) else {
            self.path.clear();
            return;
        };
        let crop = self.doc.crop;
        self.path = path(&self.blocks, p)
            .into_iter()
            .map(|b| Block {
                r: b.r.intersect(crop),
                ..b
            })
            .filter(|b| b.r.w > 5. && b.r.h > 5.)
            .collect();
        if self.path.last().is_none_or(|b| b.r != crop) {
            self.path.push(Block::new(Kind::Screen, crop, -1));
        }
        self.path = thin(&self.path, self.held.as_ref());
        self.up = level(&self.path, self.rank, self.held.as_ref());
        let snaps = self.mode.snaps() && self.grip(p).is_none();
        if let (Mode::Draw(tool), true) = (self.mode, snaps) {
            if let Some(b) = self.path.get(self.up) {
                let r = match tool {
                    Tool::Rect => b.r.grow(1., 1.),
                    Tool::Oval => b.r.grow(8., 8.),
                    _ => b.r,
                };
                self.ghost = Some(Shape {
                    seed: 1,
                    ..self.shape(tool, Form::Box(r))
                });
            }
        }
    }

    fn wider(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.path.is_empty() {
            return;
        }
        self.up = self.up.saturating_add_signed(by).min(self.path.len() - 1);
        self.held = Some(self.path[self.up].clone());
        self.rank = self.path[self.up].kind.rank();
        self.aim();
        cx.notify();
    }

    fn shape_at(&self, p: Pt) -> Option<usize> {
        let slack = 7. / self.zoom;
        self.doc.shapes.iter().rposition(|s| s.hit(p, slack))
    }

    /// The shape that pressing at `p` takes, and which of its handles. While
    /// drawing only the selected one can be taken: a new one may start on any
    /// other.
    fn grip(&self, p: Pt) -> Option<(usize, Option<usize>)> {
        let near = 9. / self.zoom;
        let handle = self.selected.and_then(|i| {
            let handles = self.doc.shapes.get(i)?.handles();
            Some((i, Some(handles.iter().position(|h| h.dist(p) < near)?)))
        });
        handle.or_else(|| {
            let i = self.shape_at(p)?;
            (self.mode == Mode::Pick || self.selected == Some(i)).then_some((i, None))
        })
    }

    fn pixel(&self, p: Pt) -> Option<(u32, u32)> {
        let q = self.picture.as_ref()?.pix();
        let at = |v: f32, max: u32| ((v * self.k).max(0.) as u32).min(max.max(1) - 1);
        (q.w > 0 && q.h > 0).then(|| (at(p.x, q.w), at(p.y, q.h)))
    }

    fn color_at(&self, p: Pt) -> Option<u32> {
        let (x, y) = self.pixel(p)?;
        let [b, g, r, _] = self.picture.as_ref()?.pix().at(x, y);
        Some(u32::from_be_bytes([0, r, g, b]))
    }

    /// The distances from `p` to the next edge: the shorter way, the longer way.
    fn gaps(&self, p: Pt) -> Option<[(Pt, Pt); 2]> {
        let (x, y) = self.pixel(p)?;
        let r = patch::reach(self.picture.as_ref()?.pix(), x, y);
        let at = |x: u32, y: u32| pt(x as f32 / self.k, y as f32 / self.k);
        let across = (at(r.left, y), at(r.right, y));
        let down = (at(x, r.top), at(x, r.bottom));
        Some(if r.right - r.left < r.bottom - r.top {
            [across, down]
        } else {
            [down, across]
        })
    }

    // ── The view ─────────────────────────────────────

    /// The zoom that fills the width, and the one that fills the height.
    fn fills(&self) -> (f32, f32) {
        let (w, h) = self.doc.size();
        (
            (self.stage.w - 2. * MARGIN) / w,
            (self.stage.h - TOP - MARGIN) / h,
        )
    }

    fn fit(&self) -> f32 {
        let ((w, h), (x, y)) = (self.doc.size(), self.fills());
        // A long capture fills the width and is moved.
        let fit = if h > w * 1.3 { x } else { x.min(y) };
        fit.clamp(0.05, 1.)
    }

    /// What is left of the stage around the picture; below zero it is cut off.
    fn spare(&self) -> (f32, f32) {
        let (w, h) = self.doc.size();
        (
            self.stage.w - 2. * MARGIN - w * self.zoom,
            self.stage.h - TOP - MARGIN - h * self.zoom,
        )
    }

    /// Where the finished picture's top left is in the window.
    fn sheet(&self) -> Pt {
        let (x, y) = self.spare();
        pt(
            self.stage.x + MARGIN + x / 2. - self.scroll.x,
            self.stage.y + TOP + y / 2. - self.scroll.y,
        )
    }

    fn map(&self, scale: f32) -> Map {
        let (at, pad) = (self.sheet(), self.doc.pad());
        Map {
            origin: pt(
                at.x + (pad - self.doc.crop.x) * self.zoom,
                at.y + (pad - self.doc.crop.y) * self.zoom,
            ),
            zoom: self.zoom,
            scale,
        }
    }

    /// `free` lets the picture go almost out of the stage. Else one that fits
    /// stays in the middle, and a larger one at least fills the stage.
    fn scroll_to(&mut self, x: f32, y: f32, free: bool) {
        let ((w, h), (right, down)) = (self.doc.size(), self.spare());
        let most = |size: f32, room: f32, spare: f32| {
            let half = if free {
                (size * self.zoom + room) / 2. - KEEP
            } else {
                -spare / 2.
            };
            half.max(0.)
        };
        let (across, along) = (most(w, self.stage.w, right), most(h, self.stage.h, down));
        self.scroll = pt(x.clamp(-across, across), y.clamp(-along, along));
        self.fitted = false;
    }

    /// Zooms so that what is at `at` in the window stays there.
    fn zoom_to(&mut self, zoom: f32, at: Option<Pt>, cx: &mut Context<Self>) {
        let at = at
            .filter(|p| self.stage.contains(*p))
            .unwrap_or(self.stage.center());
        let before = self.sheet();
        let (u, v) = ((at.x - before.x) / self.zoom, (at.y - before.y) / self.zoom);
        // Out to where the whole picture takes half of the stage.
        let ((x, y), closer) = (self.fills(), zoom > self.zoom);
        self.zoom = zoom.clamp((x.min(y).min(1.) / 2.).max(0.01), 8.);
        self.scroll = pt(0., 0.);
        let middle = self.sheet();
        let x = middle.x + u * self.zoom - at.x;
        let y = middle.y + v * self.zoom - at.y;
        // Zooming out brings back a picture that was moved away.
        self.scroll_to(x, y, closer);
        cx.notify();
    }

    /// Called while the stage is laid out.
    fn laid_out(&mut self, stage: Rect, cx: &mut Context<Self>) {
        let before = (self.stage, self.zoom, self.scroll);
        self.stage = stage;
        if self.fitted {
            self.zoom = self.fit();
            // A long capture starts at its top.
            self.scroll = pt(0., self.spare().1.min(0.) / 2.);
        } else if stage != before.0 {
            self.scroll_to(self.scroll.x, self.scroll.y, true);
        }
        if (self.stage, self.zoom, self.scroll) != before {
            cx.notify();
        }
    }

    /// The picture for the crop, and a cover for every highlighter and blur.
    fn prepare(&mut self, window: &mut Window) {
        let Some(picture) = self.picture.clone() else {
            return;
        };
        let crop = self.doc.crop;
        if self.shown.as_ref().is_none_or(|(c, _)| *c != crop) {
            let shown = if crop == self.full {
                picture.clone()
            } else {
                let (x, y, w, h) = draw::pixels(crop, self.k, picture.pix());
                Arc::new(Picture::new(picture.pix().crop(x, y, w, h)))
            };
            if let Some((_, old)) = self.shown.replace((crop, shown)) {
                old.forget(window);
            }
        }
        let mut covers = HashMap::new();
        for s in self.doc.shapes.iter().chain(&self.ghost) {
            let (Form::Box(r), Tool::Mark | Tool::Blur) = (&s.form, s.tool) else {
                continue;
            };
            let r = r.intersect(self.full);
            if r.is_empty() {
                continue;
            }
            let key = cover_key(s, r);
            let made = self.covers.remove(&key).unwrap_or_else(|| {
                Arc::new(Picture::new(draw::cover(picture.pix(), self.k, r, s)))
            });
            covers.insert(key, made);
        }
        for (_, old) in std::mem::replace(&mut self.covers, covers) {
            old.forget(window);
        }
    }

    // ── Input ────────────────────────────────────────

    fn to_doc(&self, p: Point<Pixels>) -> Pt {
        self.map(1.).back(pt(p.x.into(), p.y.into()))
    }

    fn pressed(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing.is_some() {
            self.write_done(true, window, cx);
            if self.mode != Mode::Hand {
                return;
            }
        }
        window.focus(&self.focus);
        if self.mode == Mode::Hand {
            return self.grab_sheet(e, window, cx);
        }
        let p = self.to_doc(e.position);
        let had_area = self.area.is_some();
        let grab = match self.grip(p) {
            Some((i, Some(n))) => Grab::Stretch(n, self.doc.shapes[i].clone()),
            Some((i, None)) => {
                self.selected = Some(i);
                self.area = None;
                let s = self.doc.shapes[i].clone();
                if let (2, Form::Text(at, text)) = (e.click_count, &s.form) {
                    let (at, text) = (*at, text.clone());
                    // Or the click would take the focus back.
                    window.prevent_default();
                    (self.ink, self.size, self.selected) = (s.color, s.size, None);
                    self.style.label = s.style.label;
                    return self.write(at, &text, Some(i), window, cx);
                }
                Grab::Move(s)
            }
            None => {
                self.selected = None;
                match self.mode {
                    Mode::Pick | Mode::Hand => Grab::Area,
                    Mode::Drop | Mode::Draw(Tool::Rule | Tool::Text) => Grab::New(Vec::new()),
                    Mode::Draw(_) => Grab::New(vec![p]),
                }
            }
        };
        self.drag = Some(Drag {
            from: p,
            grab,
            before: self.doc.clone(),
            moved: false,
            had_area,
        });
        cx.notify();
    }

    /// The hand moves the picture, and so do the right and the middle button
    /// with every tool.
    fn grab_sheet(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.pan = Some((e.position, self.scroll));
        if let Some((_, used)) = &mut self.lent {
            *used = true;
        }
        cx.notify();
    }

    /// The key of the hand went down, or is `held` down.
    fn lend(&mut self, held: bool, cx: &mut Context<Self>) {
        match &mut self.lent {
            Some((_, used)) => *used |= held,
            None if self.mode != Mode::Hand && self.drag.is_none() => {
                self.lent = Some((self.mode, held));
                self.mode = Mode::Hand;
                self.ghost = None;
                cx.notify();
            }
            None => {}
        }
    }

    fn key_up(&mut self, e: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let hand = app::settings(cx).keys.get(Act::Hand);
        if !hand.ends_with(&e.keystroke.key) {
            return;
        }
        if let Some((mode, true)) = self.lent.take() {
            self.mode = mode;
            self.aim();
            cx.notify();
        }
    }

    /// `over`: the pointer is on the stage itself, not on a panel above it.
    fn moved(&mut self, e: &MouseMoveEvent, over: bool, cx: &mut Context<Self>) {
        if let Some((from, scroll)) = self.pan {
            let by = e.position - from;
            let (x, y) = (f32::from(by.x), f32::from(by.y));
            self.scroll_to(scroll.x - x, scroll.y - y, true);
            return cx.notify();
        }
        let p = self.to_doc(e.position);
        let Some(mut drag) = self.drag.take() else {
            let on = over && self.writing.is_none();
            if on || self.pointer.is_some() {
                self.pointer = on.then_some(p);
                self.aim();
                cx.notify();
            }
            return;
        };
        let still = matches!(&drag.grab, Grab::New(points) if points.is_empty());
        if still || (!drag.moved && drag.from.dist(p) * self.zoom < 4.) {
            self.drag = Some(drag);
            return;
        }
        drag.moved = true;
        self.pointer = None;
        match &mut drag.grab {
            Grab::Area => {
                self.area = Some(Rect::span(drag.from, p).intersect(self.doc.crop));
            }
            Grab::New(points) => {
                if let Mode::Draw(tool) = self.mode {
                    let form = match tool {
                        Tool::Arrow => Form::Line(drag.from, p),
                        Tool::Number => Form::Number(drag.from, self.number()),
                        Tool::Pen => {
                            points.push(p);
                            Form::Path(points.clone())
                        }
                        _ => Form::Box(Rect::span(drag.from, p)),
                    };
                    let mut s = Shape {
                        seed: 1,
                        ..self.shape(tool, form)
                    };
                    // Pulled out of the number, an arrow comes along.
                    if tool == Tool::Number && !s.bounds().contains(p) {
                        (s.style.arrow, s.tail) = (true, Some(p));
                    }
                    self.ghost = Some(s);
                }
            }
            Grab::Move(s) => {
                let to = s.moved(p.x - drag.from.x, p.y - drag.from.y);
                if let Some(shape) = self.selected.and_then(|i| self.doc.shapes.get_mut(i)) {
                    *shape = to;
                }
            }
            Grab::Stretch(n, s) => {
                let to = s.stretched(*n, p);
                if let Some(shape) = self.selected.and_then(|i| self.doc.shapes.get_mut(i)) {
                    *shape = to;
                }
            }
        }
        self.drag = Some(drag);
        cx.notify();
    }

    fn released(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        let p = self.to_doc(e.position);
        cx.notify();
        if !drag.moved {
            self.pointer = Some(p);
            self.aim();
            if matches!(drag.grab, Grab::Move(_) | Grab::Stretch(..)) {
                return;
            }
            return self.clicked(p, e.modifiers.shift, drag.had_area, window, cx);
        }
        match drag.grab {
            Grab::Area => {
                self.area.take_if(|r| r.w < 6. || r.h < 6.);
            }
            Grab::New(_) => {
                if let Some(mut s) = self.ghost.take() {
                    s.seed = now_ms() as u32;
                    self.add(s, cx);
                }
            }
            Grab::Move(_) | Grab::Stretch(..) => {
                let doc = std::mem::replace(&mut self.doc, drag.before);
                self.put(doc, cx);
            }
        }
    }

    fn clicked(
        &mut self,
        p: Pt,
        shift: bool,
        had_area: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.doc.crop.contains(p) {
            self.area = None;
            return;
        }
        match self.mode {
            Mode::Pick => {
                let hot = self.path.get(self.up).map(|b| b.r);
                self.area = hot.filter(|_| !had_area);
            }
            Mode::Hand => {}
            Mode::Drop => {
                if let Some(color) = self.color_at(p) {
                    let text = app::settings(cx).color.write(color);
                    let ok = system::copy_text(&text).is_ok();
                    let text = if ok {
                        format!("{text} 복사됨")
                    } else {
                        "복사하지 못했습니다".into()
                    };
                    Toast::say(self, |e| &mut e.toast, text, ok, Some(color), cx);
                }
            }
            Mode::Draw(Tool::Number) => {
                let shape = self.shape(Tool::Number, Form::Number(p, self.number()));
                self.add(shape, cx);
            }
            Mode::Draw(Tool::Text) => {
                let f = text_size(self.size);
                self.write(pt(p.x, p.y - f * 0.85), "", None, window, cx);
            }
            Mode::Draw(Tool::Rule) => {
                if let Some([short, long]) = self.gaps(p) {
                    let (a, b) = if shift { long } else { short };
                    let shape = self.shape(Tool::Rule, Form::Line(a, b));
                    self.add(shape, cx);
                }
            }
            Mode::Draw(_) => {
                if let Some(mut s) = self.ghost.take() {
                    s.seed = now_ms() as u32;
                    self.add(s, cx);
                    self.aim();
                }
            }
        }
    }

    fn write(
        &mut self,
        at: Pt,
        text: &str,
        old: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            let mut input = TextInput::new("", cx);
            input.set_text(text, cx);
            input
        });
        let events = cx.subscribe_in(&input, window, |e, _, event, window, cx| match event {
            InputEvent::Submit => e.write_done(true, window, cx),
            InputEvent::Cancel => e.write_done(false, window, cx),
            InputEvent::Changed => cx.notify(),
        });
        input.read(cx).focus(window);
        let handle = gpui::Focusable::focus_handle(input.read(cx), cx);
        let blur = cx.on_blur(&handle, window, |e, window, cx| {
            e.write_done(true, window, cx)
        });
        self.pointer = None;
        self.ghost = None;
        self.writing = Some(Writing {
            at,
            old,
            input,
            _events: events,
            _blur: blur,
        });
        cx.notify();
    }

    /// The text being written, as it is going to be.
    fn draft(&self, w: &Writing, text: String) -> Shape {
        let mut s = self.shape(Tool::Text, Form::Text(w.at, text));
        if let Some(old) = w.old.and_then(|i| self.doc.shapes.get(i)) {
            (s.tail, s.wide, s.seed) = (old.tail, old.wide, old.seed);
        }
        s
    }

    fn write_done(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(w) = self.writing.take() else {
            return;
        };
        let text = w.input.read(cx).text().trim().to_string();
        window.focus(&self.focus);
        cx.notify();
        if !keep {
            return;
        }
        let empty = text.is_empty();
        let shape = self.draft(&w, text);
        let mut doc = self.doc.clone();
        match (w.old, empty) {
            (None, true) => return,
            (None, false) => return self.add(shape, cx),
            (Some(i), true) => drop(doc.shapes.remove(i)),
            (Some(i), false) => {
                doc.shapes[i] = shape;
                self.selected = Some(i);
            }
        }
        if doc != self.doc {
            self.put(doc, cx);
        }
    }

    /// Scrolling zooms where the pointer is, as on a map. Sideways, or with ⇧,
    /// it moves the picture.
    fn wheel(&mut self, e: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (dx, dy) = match e.delta {
            ScrollDelta::Pixels(d) => (f32::from(d.x), f32::from(d.y)),
            ScrollDelta::Lines(d) => (d.x * 40., d.y * 40.),
        };
        if e.modifiers.alt {
            let step = native::turn(&mut self.wheel, e);
            if step != 0 {
                self.wider(-step, cx);
            }
        } else if e.modifiers.shift || dx.abs() > dy.abs() {
            self.scroll_to(self.scroll.x - dx, self.scroll.y - dy, true);
            cx.notify();
        } else {
            let at = pt(e.position.x.into(), e.position.y.into());
            let by = (dy / 400.).clamp(-0.25, 0.25).exp();
            self.zoom_to(self.zoom * by, Some(at), cx);
        }
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = pressed(&e.keystroke);
        if self.writing.is_some() && !["cmd-c", "cmd-s"].contains(&key.as_str()) {
            return;
        }
        match key.as_str() {
            "cmd-c" => self.copy(window, cx),
            "cmd-s" => self.save(window, cx),
            "cmd-z" => self.step(true, cx),
            "shift-cmd-z" => self.step(false, cx),
            "cmd-=" | "shift-cmd-=" | "shift-cmd-+" => self.zoom_to(self.zoom * 1.25, None, cx),
            "cmd--" => self.zoom_to(self.zoom * 0.8, None, cx),
            "cmd-0" => self.zoom_to(1., None, cx),
            // First what is going on, then what is picked, then the window.
            "escape" => {
                if let Some(drag) = self.drag.take() {
                    self.doc = drag.before;
                    (self.ghost, self.area) = (None, None);
                } else if self.area.is_some() || self.selected.is_some() {
                    (self.area, self.selected) = (None, None);
                } else {
                    window.remove_window();
                }
                cx.notify();
            }
            "enter" => self.crop(cx),
            "backspace" | "delete" => {
                if let Some(i) = self.selected.take() {
                    let mut doc = self.doc.clone();
                    doc.shapes.remove(i);
                    self.put(doc, cx);
                }
            }
            _ => {
                let keys = &app::settings(cx).keys;
                let act = keys
                    .find(Scope::Editor, &key)
                    .or_else(|| keys.find(Scope::Taking, &key));
                match act {
                    Some(Act::Wider) => self.wider(1, cx),
                    Some(Act::Narrower) => self.wider(-1, cx),
                    Some(Act::Blur) if self.area.is_some() => self.hide(cx),
                    Some(Act::Hand) => self.lend(e.is_held, cx),
                    Some(Act::Backdrop) => self.toggle(Side::Backdrop, cx),
                    Some(Act::Read) => self.toggle(Side::Read, cx),
                    Some(act) => {
                        let tool = TOOLS
                            .iter()
                            .flat_map(|g| g.iter())
                            .find(|(_, _, a)| *a == act);
                        match tool {
                            Some((mode, ..)) => self.set_mode(*mode, cx),
                            None => return,
                        }
                    }
                    None => return,
                }
            }
        }
        cx.stop_propagation();
    }

    fn toggle(&mut self, side: Side, cx: &mut Context<Self>) {
        self.side = Some(side).filter(|s| self.side != Some(*s));
        // The text can be of a part, which is picked like one to crop.
        if self.side == Some(Side::Read) && self.mode != Mode::Pick {
            let area = self.area;
            self.set_mode(Mode::Pick, cx);
            self.area = area;
        }
        cx.notify();
    }

    // ── Results ──────────────────────────────────────

    /// The finished picture, or only the picked area of it.
    fn finished(&self, cx: &App) -> Option<Task<Result<(Bitmap, f32), String>>> {
        let (picture, half) = (self.picture.clone()?, app::settings(cx).half);
        let mut item = self.model.read(cx).library.get(&self.id)?.clone();
        item.doc = self.doc.clone();
        let area = self.area;
        Some(
            cx.background_executor()
                .spawn(async move { app::render(&item, picture.pix(), area, half) }),
        )
    }

    /// Copies the picture, or the picked area, and closes the window. The
    /// capture stays in the library with everything drawn on it.
    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A text still being written is part of the picture.
        self.write_done(true, window, cx);
        let Some(picture) = self.finished(cx) else {
            return;
        };
        let work = cx.background_executor().spawn(async move {
            let (b, k) = picture.await?;
            system::copy_png(&pic::png(b.pix(), k)?)
        });
        cx.spawn_in(window, async move |this, cx| {
            let copied = work.await;
            let _ = this.update_in(cx, |e, window, cx| match copied {
                Ok(()) => window.remove_window(),
                Err(err) => {
                    app::log("copy", err);
                    let text = "복사하지 못했습니다";
                    Toast::say(e, |e| &mut e.toast, text, false, None, cx);
                }
            });
        })
        .detach();
    }

    /// Of the picked area, or of the whole picture.
    fn copy_text(&mut self, cx: &mut Context<Self>) {
        let text = prose(&self.seen(), app::settings(cx).join);
        let (say, ok) = if text.is_empty() {
            (self.no_text(), false)
        } else if system::copy_text(&text).is_ok() {
            ("텍스트 복사됨", true)
        } else {
            ("복사하지 못했습니다", false)
        };
        Toast::say(self, |e| &mut e.toast, say, ok, None, cx);
    }

    fn no_text(&self) -> &'static str {
        if self.read {
            "인식된 텍스트가 없습니다"
        } else {
            "텍스트를 인식하고 있습니다"
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.write_done(true, window, cx);
        let settings = app::settings(cx).clone();
        let Some(picture) = self.finished(cx) else {
            return;
        };
        let work = cx.background_executor().spawn(async move {
            let (b, k) = picture.await?;
            app::write_picture(b.pix(), k, &settings)
        });
        cx.spawn(async move |this, cx| {
            let saved = work.await.map_err(|err| app::log("save", err)).is_ok();
            let _ = this.update(cx, |e, cx| {
                let text = if saved {
                    "저장됨"
                } else {
                    "저장하지 못했습니다"
                };
                Toast::say(e, |e| &mut e.toast, text, saved, None, cx);
            });
        })
        .detach();
    }

    // ── Drawing ──────────────────────────────────────

    fn paint_stage(&self, window: &mut Window, cx: &mut App) {
        let map = self.map(window.scale_factor());
        let doc = &self.doc;
        let frame = map.rect(doc.crop);
        let radius = match doc.backdrop {
            Some(b) => b.round,
            None if doc.crop == self.full => self.radius,
            None => 0.,
        };
        let round = radius * self.zoom;
        if let Some(b) = doc.backdrop {
            let pad = b.pad;
            let sheet = map.rect(doc.crop.grow(pad, pad));
            window.paint_quad(gpui::fill(app::area(sheet), c(b.color)));
            if b.shade > 0. {
                let shadow = gpui::BoxShadow {
                    color: alpha(0, draw::shadow(b.shade)),
                    offset: point(px(0.), px(pad * 0.25 * self.zoom)),
                    blur_radius: px(pad * self.zoom / 2.),
                    spread_radius: px(0.),
                };
                window.with_content_mask(
                    Some(gpui::ContentMask {
                        bounds: app::area(sheet),
                    }),
                    |window| {
                        window.paint_shadows(app::area(frame), px(round).into(), &[shadow]);
                    },
                );
            }
        }
        let Some((_, shown)) = &self.shown else {
            return;
        };
        shown.paint(app::area(frame), px(round), window);

        let inside = Some(gpui::ContentMask {
            bounds: app::area(frame),
        });
        window.with_content_mask(inside, |window| {
            let all = || doc.shapes.iter().chain(&self.ghost);
            for s in all() {
                if let (Form::Box(r), Tool::Mark | Tool::Blur) = (&s.form, s.tool) {
                    let r = r.intersect(self.full);
                    if let Some(p) = self.covers.get(&cover_key(s, r)) {
                        let q = if s.tool == Tool::Mark { 4. } else { 0. };
                        p.paint(app::area(map.rect(r)), px(q * self.zoom), window);
                    }
                }
            }
            let spots: Vec<Rect> = all()
                .filter_map(|s| match (&s.form, s.tool) {
                    (Form::Box(r), Tool::Spot) => Some(*r),
                    _ => None,
                })
                .collect();
            if !spots.is_empty() {
                paint::spotlight(&map, doc.crop, radius, &spots, draw::DIM, window);
            }
            let edited = self.writing.as_ref().and_then(|w| w.old);
            for (i, s) in doc.shapes.iter().enumerate() {
                if edited == Some(i) {
                    continue;
                }
                for op in s.ops() {
                    paint::op(&map, &op, 1., window, cx);
                }
            }
            if let Some(w) = &self.writing {
                // The letters themselves are in the field on top. It has only
                // one line, and room for the caret when there are none.
                let text = Some(w.input.read(cx).text()).filter(|t| !t.is_empty());
                let mut s = self.draft(w, text.unwrap_or("가".into()));
                s.wide = None;
                for op in s.ops() {
                    if !matches!(op, Op::Text { .. }) {
                        paint::op(&map, &op, 1., window, cx);
                    }
                }
            }
            // A preview is pale until the click; while dragging it is real.
            let a = if self.drag.is_some() { 1. } else { 0.55 };
            for op in self.ghost.iter().flat_map(|s| s.ops()) {
                paint::op(&map, &op, a, window, cx);
            }
            let free = self.pointer.filter(|p| self.grip(*p).is_none());
            if let (Mode::Draw(Tool::Rule), Some(p)) = (self.mode, free) {
                if let Some([short, long]) = self.gaps(p).filter(|_| doc.crop.contains(p)) {
                    let ops: Vec<Op> = [(long, 0x8a8a8a), (short, self.ink)]
                        .into_iter()
                        .flat_map(|((a, b), c)| doc::rule(a, b, c))
                        .collect();
                    for op in ops {
                        paint::op(&map, &op, 1., window, cx);
                    }
                }
            }
        });

        // From here on only what helps editing; none of it is in the result.
        let free = self.pointer.is_some_and(|p| self.grip(p).is_none());
        let hot = self.path.get(self.up).filter(|_| free);
        if let Some(b) = hot.filter(|_| self.drag.is_none()) {
            if self.mode == Mode::Pick && self.area.is_none() {
                frame::outline(map.rect(b.r), 6., 0.85, window);
            } else if matches!(self.mode, Mode::Draw(Tool::Mark | Tool::Spot | Tool::Blur)) {
                frame::ring(map.rect(b.r), 4., 0., 1.5, alpha(GUIDE, 1.), window);
            }
        }
        if let Some(r) = self.area {
            let r = map.rect(r);
            frame::dim(frame, Some((r, 0.)), 0.45, window);
            frame::ring(r, 0., 0., 1.5, alpha(GUIDE, 1.), window);
            frame::marks(r, 0xffffff, 1., window);
        }
        if let Some(s) = self.selected.and_then(|i| doc.shapes.get(i)) {
            // It would hide the line whose width is being chosen; the handles of
            // these are enough.
            let bare = matches!(s.tool, Tool::Rect | Tool::Arrow | Tool::Rule | Tool::Text)
                || s.tool == Tool::Spot && s.style.line;
            if !bare {
                let r = map.rect(s.bounds());
                frame::ring(r, 0., 4., 1.5, alpha(GUIDE, 1.), window);
            }
            for h in s.handles() {
                paint::handle(map.pt(h), window);
            }
        }
        if let (Some(glass), Some(p)) = (&self.glass, self.pointer) {
            loupe::paint(glass, loupe::place(map.pt(p), self.stage), window);
        }
    }

    fn head(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let keys = app::settings(cx).keys.clone();
        let mut head = header(false);
        for (n, group) in TOOLS.iter().enumerate() {
            if n > 0 {
                head = head.child(sep());
            }
            for &(mode, i, act) in *group {
                head = head.child(
                    icon_button(name(act), i, Look::On(self.mode == mode))
                        .tooltip(tip(name(act), keys.get(act)))
                        .on_click(cx.listener(move |e, _, _, cx| e.set_mode(mode, cx))),
                );
            }
        }
        let side = |s: Side, i: Icon, act: Act| {
            icon_button(name(act), i, Look::On(self.side == Some(s)))
                .tooltip(tip(name(act), keys.get(act)))
                .on_click(cx.listener(move |e, _, _, cx| e.toggle(s, cx)))
        };
        let sides = [
            side(Side::Backdrop, Icon::Backdrop, Act::Backdrop),
            side(Side::Read, Icon::Text, Act::Read),
        ];
        let look = |some: bool| if some { Look::Plain } else { Look::Disabled };
        head.child(div().flex_1())
            .child(
                icon_button("undo", Icon::Undo, look(!self.past.is_empty()))
                    .tooltip(tip("실행 취소", "cmd-z"))
                    .on_click(cx.listener(|e, _, _, cx| e.step(true, cx))),
            )
            .child(
                icon_button("redo", Icon::Redo, look(!self.next.is_empty()))
                    .tooltip(tip("다시 실행", "shift-cmd-z"))
                    .on_click(cx.listener(|e, _, _, cx| e.step(false, cx))),
            )
            .child(sep())
            .children(sides)
            .child(
                icon_button("pin", Icon::Pin, Look::Plain)
                    .tooltip(tip("화면에 고정", ""))
                    .on_click(cx.listener(|e, _, window, cx| {
                        e.write_done(true, window, cx);
                        let id = e.id.clone();
                        cx.defer(move |cx| pin::open(&id, cx));
                    })),
            )
            .child(
                icon_button("save", Icon::Save, Look::Plain)
                    .tooltip(tip("파일로 저장", "cmd-s"))
                    .on_click(cx.listener(|e, _, window, cx| e.save(window, cx))),
            )
            .child(sep())
            .child(
                button("copy", Tone::Ink)
                    .child("복사")
                    .child(key("cmd-c", 0x666666))
                    .on_click(cx.listener(|e, _, window, cx| e.copy(window, cx))),
            )
    }

    /// The looks of the selected shape, or of the next one.
    fn style_bar(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let tool = self.styled()?;
        let on = self.selected.and_then(|i| self.doc.shapes.get(i)).cloned();
        let s = on.unwrap_or_else(|| self.shape(tool, Form::Path(Vec::new())));
        let width = match tool {
            Tool::Mark | Tool::Rule => None,
            Tool::Text | Tool::Number => Some("크기"),
            Tool::Blur => Some("강도"),
            _ => Some("굵기"),
        };
        let inks = INKS.iter().filter(|_| tool != Tool::Blur);
        let inks = inks.map(|&(color, name)| {
            square(name, Look::Plain, 32.)
                .child(ringed(dot(color), color == s.color))
                .tooltip(tip(name, ""))
                .on_click(cx.listener(move |e, _, _, cx| e.recolor(color, cx)))
        });
        let bar = pop()
            .occlude()
            .flex()
            .items_center()
            .gap(px(2.))
            .children(inks)
            .when_some(width, |d, name| {
                let range = (1., THICK, 1.);
                d.when(tool != Tool::Blur, |d| d.child(sep())).child(
                    row()
                        .gap(px(10.))
                        .px(px(8.))
                        .child(div().text_color(c(MUTED)).child(name))
                        .child(self.slider(name, s.size, range, true, Editor::thicken, cx)),
                )
            })
            .children(choices(tool, s.style).into_iter().flat_map(|group| {
                let buttons = group.into_iter().map(|(i, name, on, set)| {
                    icon_button(name, i, Look::On(on))
                        .tooltip(tip(name, ""))
                        .on_click(cx.listener(move |e, _, _, cx| {
                            set(&mut e.style);
                            e.restyle(|s| set(&mut s.style), cx);
                        }))
                        .into_any_element()
                });
                std::iter::once(sep().into_any_element()).chain(buttons)
            }));
        Some(
            div()
                .absolute()
                .top(px(8.))
                .w_full()
                .flex()
                .justify_center()
                .child(bar),
        )
    }

    fn panel(&self, side: Side, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = div()
            .id("side")
            .w(px(264.))
            .flex_none()
            .h_full()
            .p(px(16.))
            .overflow_y_scroll()
            .border_l_1()
            .border_color(ca(LINE))
            .bg(c(BG))
            .flex()
            .flex_col()
            .gap(px(12.));
        match side {
            Side::Backdrop => {
                let now = self.doc.backdrop;
                let (pad, round, shade) = now.map_or((0., 0., 0.), |b| (b.pad, b.round, b.shade));
                type Set = fn(&mut Editor, f32);
                let slides: [(_, _, _, Set); 3] = [
                    ("여백", pad, (0., 120., 4.), |e, v| {
                        e.reframe(|b| b.pad = v)
                    }),
                    ("모서리", round, (0., 32., 2.), |e, v| {
                        e.reframe(|b| b.round = v)
                    }),
                    ("그림자", shade, (0., 100., 4.), |e, v| {
                        e.reframe(|b| b.shade = v)
                    }),
                ];
                let none = square("none", Look::Plain, 34.)
                    .child(ringed(
                        div()
                            .size(px(22.))
                            .rounded(px(7.))
                            .border_1()
                            .border_color(c(FAINT))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(Icon::Close, FAINT).size(px(12.))),
                        now.is_none(),
                    ))
                    .tooltip(tip("없음", ""))
                    .on_click(cx.listener(|e, _, _, cx| e.set_backdrop(None, cx)));
                let swatches = BACKDROPS.iter().enumerate().map(|(i, &color)| {
                    let face = div()
                        .size(px(22.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(ca(0xffffff40))
                        .bg(c(color));
                    square(("back", i), Look::Plain, 34.)
                        .child(ringed(face, now.is_some_and(|b| b.color == color)))
                        .on_click(cx.listener(move |e, _, _, cx| e.set_backdrop(Some(color), cx)))
                });
                panel
                    .child(title("배경"))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(4.))
                            .mx(px(-6.))
                            .child(none)
                            .children(swatches),
                    )
                    .children(slides.map(|(name, v, range, to)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .h(px(24.))
                            .text_color(c(MUTED))
                            .child(div().w(px(48.)).child(name))
                            .child(self.slider(name, v, range, now.is_some(), to, cx).flex_1())
                    }))
            }
            Side::Read => {
                let lines = self.seen();
                let join = app::settings(cx).join;
                let text = prose(&lines, join);
                let of = match self.area {
                    Some(_) => "선택한 영역의 텍스트입니다",
                    None => "이미지에서 드래그하거나 블록을 클릭하면 그 부분만 표시합니다",
                };
                let of = div()
                    .text_size(px(SMALL))
                    .line_height(px(18.))
                    .text_color(c(FAINT))
                    .child(of);
                panel.child(title("텍스트")).child(of).map(|d| {
                    if text.is_empty() {
                        return d.child(div().text_color(c(MUTED)).child(self.no_text()));
                    }
                    d.child(div().line_height(px(22.)).child(text)).child(
                        row()
                            .mx(px(-8.))
                            .when(wraps(&lines), |d| {
                                d.child(check("join", join, "줄바꿈 제거").on_click(cx.listener(
                                    |_, _, _, cx| {
                                        app::change(cx, |s| s.join = !s.join);
                                        cx.notify();
                                    },
                                )))
                            })
                            .child(div().flex_1())
                            .child(
                                button("copy-text", Tone::Fill)
                                    .child("텍스트 복사")
                                    .on_click(cx.listener(|e, _, _, cx| e.copy_text(cx))),
                            ),
                    )
                })
            }
        }
    }

    /// The text that can be seen, of the picked area if there is one.
    fn seen(&self) -> Vec<Line> {
        let area = self.area.unwrap_or(self.doc.crop);
        within(&self.lines, area, &self.doc.hidden())
    }

    /// A track to click on or drag along, and the value. `to` takes every value
    /// on the way; the whole drag is one undo step.
    fn slider(
        &self,
        name: &'static str,
        v: f32,
        (min, max, step): (f32, f32, f32),
        on: bool,
        to: fn(&mut Editor, f32),
        cx: &Context<Self>,
    ) -> gpui::Div {
        const TRACK: f32 = 124.;
        let part = (v - min) / (max - min);
        let set = move |e: &mut Editor, x: Pixels, cx: &mut Context<Editor>| {
            let part = (f32::from(x) / TRACK).clamp(0., 1.);
            e.sliding.get_or_insert_with(|| e.doc.clone());
            to(e, ((min + part * (max - min)) / step).round() * step);
            cx.notify();
        };
        let left = Rc::new(Cell::new(px(0.)));
        let seen = left.clone();
        let bar = div()
            .id(name)
            .relative()
            .flex_none()
            .w(px(TRACK))
            .h(px(20.))
            .flex()
            .items_center()
            .child(
                canvas(move |b, _, _| seen.set(b.origin.x), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(div().w_full().h(px(4.)).rounded_full().bg(ca(ON)))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .w(px(TRACK * part))
                    .h(px(4.))
                    .rounded_full()
                    .bg(c(if on { INK } else { FAINT })),
            )
            .child(
                div()
                    .absolute()
                    .left(px((TRACK - 14.) * part))
                    .size(px(14.))
                    .rounded_full()
                    .bg(c(if on { INK } else { FAINT })),
            )
            .when(on, |d| {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |e, m: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        set(e, m.position.x - left.get(), cx);
                    }),
                )
                .on_drag(Sliding(name), |_, _, _, cx| cx.new(|_| gpui::Empty))
                .on_drag_move(cx.listener(
                    move |e, m: &gpui::DragMoveEvent<Sliding>, _, cx| {
                        if m.drag(cx).0 == name {
                            set(e, m.event.position.x - m.bounds.origin.x, cx);
                        }
                    },
                ))
            });
        div().flex().items_center().gap(px(10.)).child(bar).child(
            div()
                .flex_1()
                .min_w(px(18.))
                .flex()
                .justify_end()
                .text_color(c(FG))
                .child(v.to_string()),
        )
    }

    fn hint(&self) -> &'static str {
        let (x, y) = self.spare();
        match (self.mode, self.side) {
            (Mode::Pick, Some(Side::Read)) => {
                "블록을 클릭하거나 드래그해서 텍스트를 가져올 영역을 선택합니다"
            }
            (Mode::Pick, _) if x.min(y) < -1. => {
                "손 도구나 마우스 오른쪽 버튼으로 드래그하면 이미지가 이동합니다"
            }
            (mode, _) => mode.hint(),
        }
    }

    fn foot(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (w, h) = self.doc.size();
        let k = if app::settings(cx).half {
            self.k / 2.
        } else {
            self.k
        };
        let scale = if k == 1. {
            String::new()
        } else {
            format!(" @{k}x")
        };
        div()
            .h(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .pl(px(16.))
            .pr(px(8.))
            .border_t_1()
            .border_color(ca(LINE))
            .bg(c(BG))
            .text_size(px(SMALL))
            .text_color(c(MUTED))
            .child(
                div()
                    .w(px(168.))
                    .child(format!("{} × {}{scale}", w.round(), h.round())),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_center()
                    .text_color(c(FAINT))
                    .child(self.hint()),
            )
            .child(
                icon_button("less", Icon::Less, Look::Plain)
                    .tooltip(tip("축소", "cmd--"))
                    .on_click(cx.listener(|e, _, _, cx| e.zoom_to(e.zoom * 0.8, None, cx))),
            )
            .child(
                button("zoom", Tone::Plain)
                    .w(px(60.))
                    .px_0()
                    .justify_center()
                    .font_weight(FontWeight::NORMAL)
                    .child(format!("{}%", (self.zoom * 100.).round()))
                    .tooltip(tip("실제 크기", "cmd-0"))
                    .on_click(cx.listener(|e, _, _, cx| e.zoom_to(1., None, cx))),
            )
            .child(
                icon_button("more", Icon::More, Look::Plain)
                    .tooltip(tip("확대", "cmd-="))
                    .on_click(cx.listener(|e, _, _, cx| e.zoom_to(e.zoom * 1.25, None, cx))),
            )
    }

    /// What can be done with the picked area, next to it.
    fn area_bar(&self, r: Rect, cx: &mut Context<Self>) -> impl IntoElement {
        let r = self.map(1.).rect(r);
        const HIGH: f32 = 46.;
        let y = if r.bottom() + 12. + HIGH > self.stage.bottom() {
            (r.bottom() - HIGH - 12.).min(self.stage.bottom() - HIGH - 12.)
        } else {
            r.bottom() + 12.
        };
        let blur = app::settings(cx).keys.get(Act::Blur).to_string();
        let small = |id: &'static str, i: Icon, text: &'static str, k: &str| {
            button(id, Tone::Plain)
                .child(icon(i, FG))
                .child(text)
                .child(key(k, FAINT))
        };
        anchored()
            .position(point(
                px(r.x.max(self.stage.x + 8.)),
                px(y.max(self.stage.y + 8.)),
            ))
            .snap_to_window_with_margin(px(8.))
            .child(
                pop().occlude().child(
                    row()
                        .child(
                            small("crop", Icon::Crop, "자르기", "enter")
                                .on_click(cx.listener(|e, _, _, cx| e.crop(cx))),
                        )
                        .child(
                            small("hide", Icon::Blur, "블러", &blur)
                                .on_click(cx.listener(|e, _, _, cx| e.hide(cx))),
                        )
                        .child(
                            button("read-area", Tone::Plain)
                                .child(icon(Icon::Text, FG))
                                .child("텍스트 복사")
                                .on_click(cx.listener(|e, _, _, cx| e.copy_text(cx))),
                        )
                        .child(
                            small("copy-area", Icon::Copy, "이미지 복사", "cmd-c")
                                .on_click(cx.listener(|e, _, window, cx| e.copy(window, cx))),
                        ),
                ),
            )
    }

    fn field(&self, w: &Writing, cx: &App) -> impl IntoElement {
        let at = self.map(1.).pt(w.at);
        let text = w.input.read(cx).text();
        let r = text_box(w.at, &text, self.size, None);
        let f = text_size(self.size) * self.zoom;
        let ink = match self.style.label {
            Label::Nothing => self.ink,
            _ => mccore::color::ink_on(self.ink),
        };
        div()
            .absolute()
            .left(px(at.x - self.stage.x))
            .top(px(at.y - self.stage.y))
            // A little more than the text, so the caret has a place.
            .w(px((r.w * self.zoom).max(f * 2.) + 2.))
            .h(px(r.h * self.zoom))
            .px(px(f / 2.))
            .flex()
            .items_center()
            .text_color(c(ink))
            .text_size(px(f))
            .line_height(px(f * 1.3))
            .font_weight(FontWeight::SEMIBOLD)
            .occlude()
            .child(w.input.clone())
    }
}

/// The slider being dragged.
struct Sliding(&'static str);

/// One way a shape can look: icon, name, whether it is chosen, and choosing it.
type Choice = (Icon, &'static str, bool, fn(&mut Style));

/// What there is to choose from for a tool, in groups.
fn choices(tool: Tool, s: Style) -> Vec<Vec<Choice>> {
    type Set = fn(&mut Style);
    let fill = |i, name, to: Fill, set: Set| (i, name, s.fill == to, set);
    let label = |i, name, to: Label, set: Set| (i, name, s.label == to, set);
    match tool {
        Tool::Rect => vec![
            vec![
                (Icon::Round, "둥근 모서리", !s.square, |s| {
                    s.square = false
                }),
                (Icon::Square, "직각 모서리", s.square, |s| {
                    s.square = true
                }),
            ],
            vec![
                fill(Icon::Rect, "테두리만", Fill::None, |s| {
                    s.fill = Fill::None
                }),
                fill(Icon::Half, "반투명", Fill::Half, |s| s.fill = Fill::Half),
                fill(Icon::Full, "불투명", Fill::Full, |s| s.fill = Fill::Full),
            ],
        ],
        Tool::Spot => vec![vec![
            (Icon::Unlined, "테두리 없음", !s.line, |s| {
                s.line = false
            }),
            (Icon::Rect, "테두리", s.line, |s| s.line = true),
        ]],
        Tool::Number => vec![vec![
            (Icon::Number, "번호만", !s.arrow, |s| s.arrow = false),
            (Icon::Pointed, "화살표", s.arrow, |s| s.arrow = true),
        ]],
        Tool::Text => vec![vec![
            label(Icon::Bubble, "말풍선", Label::Bubble, |s| {
                s.label = Label::Bubble
            }),
            label(Icon::Boxed, "배경 상자", Label::Box, |s| {
                s.label = Label::Box
            }),
            label(Icon::Type, "글자만", Label::Nothing, |s| {
                s.label = Label::Nothing
            }),
        ]],
        _ => Vec::new(),
    }
}

/// A pinch on a trackpad over `on`, larger by `by`.
pub fn pinch(on: &NSWindow, by: f32, cx: &mut App) {
    for w in cx.windows().iter().filter_map(|w| w.downcast::<Editor>()) {
        let _ = w.update(cx, |e, window, cx| {
            if native::ns(window).is_some_and(|w| std::ptr::eq(&*w, on)) {
                let at = window.mouse_position();
                let at = pt(at.x.into(), at.y.into());
                e.zoom_to(e.zoom * (1. + by), Some(at), cx);
            }
        });
    }
}

fn cover_key(s: &Shape, r: Rect) -> Cover {
    let bits = [r.x, r.y, r.w, r.h].map(f32::to_bits);
    (s.tool, bits, [s.color, s.size.to_bits(), s.seed])
}

fn dot(color: u32) -> gpui::Div {
    div()
        .size(px(14.))
        .rounded_full()
        .border_1()
        .border_color(ca(0xffffff40))
        .bg(c(color))
}

/// A ring around the chosen one.
fn ringed(d: gpui::Div, on: bool) -> gpui::Div {
    div()
        .p(px(2.))
        .rounded_full()
        .border(px(1.5))
        .border_color(if on { c(FG) } else { ca(0) })
        .child(d)
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prepare(window);
        let old = self.glass.take();
        if let (Mode::Drop, Some(p), Some(picture)) = (self.mode, self.pointer, &self.picture) {
            if let Some((x, y)) = self.pixel(p).filter(|_| self.doc.crop.contains(p)) {
                let at = (x as i32, y as i32);
                self.glass = Some(Arc::new(loupe::magnify(picture.pix(), at)));
            }
        }
        if let Some(old) = old {
            old.forget(window);
        }
        let read = self.pointer.filter(|_| self.glass.is_some());
        let tag = read.and_then(|p| {
            let color = self.color_at(p)?;
            let l = loupe::place(self.map(1.).pt(p), self.stage);
            let text = app::settings(cx).color.write(color);
            Some(
                anchored()
                    .position(point(px(l.x), px(l.bottom() + 6.)))
                    .snap_to_window_with_margin(px(6.))
                    .child(label(text.into(), Some(color), false)),
            )
        });
        let over = self.pointer.filter(|p| self.doc.crop.contains(*p));
        let cursor = match (self.mode, over) {
            _ if self.pan.is_some() => CursorStyle::ClosedHand,
            (Mode::Hand, _) => CursorStyle::OpenHand,
            (_, None) => CursorStyle::Arrow,
            (_, Some(p)) if self.grip(p).is_some() => CursorStyle::OpenHand,
            (Mode::Pick, _) => CursorStyle::Arrow,
            (Mode::Draw(Tool::Text), _) => CursorStyle::IBeam,
            _ => CursorStyle::Crosshair,
        };
        let (view, paints) = (cx.entity(), cx.entity());
        let stage = canvas(
            move |bounds, window, cx| {
                view.update(cx, |e, cx| e.laid_out(paint::from(bounds), cx));
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds: Bounds<Pixels>, hitbox, window, cx| {
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    paints.update(cx, |e, cx| e.paint_stage(window, cx));
                });
                // On the window, so a drag goes on outside the stage.
                let view = paints.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase.bubble() {
                        let over = hitbox.is_hovered(window);
                        view.update(cx, |v, cx| v.moved(e, over, cx));
                    }
                });
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if !phase.bubble() {
                        return;
                    }
                    paints.update(cx, |v, cx| {
                        if v.pan.take().is_some() {
                            return cx.notify();
                        }
                        if e.button != MouseButton::Left {
                            return;
                        }
                        if let Some(before) = v.sliding.take() {
                            let doc = std::mem::replace(&mut v.doc, before);
                            if doc != v.doc {
                                v.put(doc, cx);
                            }
                            v.remember(cx);
                        }
                        v.released(e, window, cx);
                    });
                });
            },
        )
        .size_full();
        let area = self.area.filter(|_| self.drag.is_none());
        base(div())
            .id("editor")
            .size_full()
            .flex()
            .flex_col()
            .bg(c(BG))
            .track_focus(&self.focus)
            .on_action(cx.listener(|e, _: &crate::CloseWindow, window, cx| {
                e.write_done(true, window, cx);
                window.remove_window();
            }))
            .on_key_down(cx.listener(Self::key))
            .on_key_up(cx.listener(Self::key_up))
            .child(self.head(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .id("stage")
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_hidden()
                            .bg(c(WELL))
                            .cursor(cursor)
                            .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
                            .on_mouse_down(MouseButton::Right, cx.listener(Self::grab_sheet))
                            .on_mouse_down(MouseButton::Middle, cx.listener(Self::grab_sheet))
                            .on_scroll_wheel(cx.listener(Self::wheel))
                            .child(stage)
                            .children(self.style_bar(cx))
                            .children(area.map(|r| self.area_bar(r, cx)))
                            .children(self.writing.as_ref().map(|w| self.field(w, cx)))
                            .children(tag),
                    )
                    .children(self.side.map(|s| self.panel(s, cx))),
            )
            .child(self.foot(cx))
            .children(self.toast.view(60.))
    }
}

/// For the tests: the document of every open editor.
#[cfg(debug_assertions)]
pub fn describe(cx: &App) -> String {
    let windows = cx.windows();
    let editors = windows.iter().filter_map(|w| w.downcast::<Editor>());
    editors
        .filter_map(|w| w.read(cx).ok())
        .map(|e| {
            let shapes: Vec<String> = e
                .doc
                .shapes
                .iter()
                .map(|s| match &s.form {
                    Form::Text(_, t) => format!("{:?}({t})", s.tool),
                    Form::Number(_, n) => format!("{:?}({n})", s.tool),
                    _ => {
                        let b = s.bounds().round_out();
                        format!("{:?}({},{} {}x{} *{})", s.tool, b.x, b.y, b.w, b.h, s.size)
                    }
                })
                .collect();
            let crop = e.doc.crop;
            let on = e.selected.and_then(|i| e.doc.shapes.get(i));
            let handles = on.map_or(Vec::new(), |s| s.handles());
            let grips: Vec<String> = handles
                .iter()
                .map(|h| e.map(1.).pt(*h))
                .map(|p| format!("{:.0},{:.0}", p.x, p.y))
                .collect();
            format!(
                "{:?} {:?} crop={}x{} shapes={shapes:?} grips={grips:?} area={:?} undo={} zoom={:.2} at=({:.0},{:.0}) lines={}",
                e.mode,
                on.map_or(e.style, |s| s.style),
                crop.w,
                crop.h,
                e.area.map(|r| (r.w.round(), r.h.round())),
                e.past.len(),
                e.zoom,
                e.sheet().x,
                e.sheet().y,
                e.lines.len()
            )
        })
        .collect::<Vec<_>>()
        .join(" | ")
}
