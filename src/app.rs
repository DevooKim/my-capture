//! The app's state and everything that can be done with a capture. Windows
//! read the state from here and call these functions; none of them talk to
//! each other.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    point, px, size, AnyWindowHandle, App, AppContext, AsyncApp, Bounds, Context, Entity, Global,
    Pixels, Render, SharedString, Task, TitlebarOptions, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions,
};
use mccore::bitmap::{Bitmap, Pix};
use mccore::blocks::{self, Block};
use mccore::doc::Doc;
use mccore::geom::{rect, Pt, Rect};
use mccore::library::{local_blocks, Item, Kind, Library};
use mccore::mac::screen::{Display, Shot};
use mccore::mac::{ax, draw, ocr, picture as pic, screen, system, windows};
use mccore::settings::{free_path, write_whole, After, Picture as Format, Settings};
use mccore::text::prose;
use mccore::time::{local, now_ms};

use crate::card::{self, Card};
use crate::picture::Picture;
use crate::shell::Shell;
use crate::{editor, eyes, frame, native, overlay, pin, reel, start};

/// Which windows exist once.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Menu,
    Card,
    Library,
    Settings,
    Start,
    /// One per capture.
    Editor(String),
}

/// What was picked on the screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub display: Display,
    /// Whole points from the display's top left.
    pub r: Rect,
    pub kind: blocks::Kind,
    pub window: Option<u32>,
    pub radius: f32,
}

/// What to do with a capture once it is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Copy,
    Edit,
    Pin,
    File,
}

pub struct Model {
    pub settings: Settings,
    pub library: Library,
    dir: PathBuf,
    pub shell: Option<Shell>,
    /// For 이전 영역 다시 캡처.
    pub last: Option<Pick>,
    /// The newest picture, so editing right after capturing reads no file.
    fresh: Option<(String, Arc<Picture>)>,
    thumbs: HashMap<String, Thumb>,
    /// How many of them stay in memory, and the clock that tells the oldest.
    thumb_room: usize,
    thumb_clock: u64,
    windows: HashMap<Key, AnyWindowHandle>,
}

/// A small picture, or nothing while it is being read.
struct Thumb {
    picture: Option<Arc<Picture>>,
    used: u64,
    /// Dropping it gives up the reading.
    _load: Option<Task<()>>,
}

struct Handle(Entity<Model>);
impl Global for Handle {}

pub fn model(cx: &App) -> Entity<Model> {
    cx.global::<Handle>().0.clone()
}

pub fn settings(cx: &App) -> &Settings {
    &cx.global::<Handle>().0.read(cx).settings
}

pub fn init(dir: PathBuf, cx: &mut App) -> Entity<Model> {
    let library = Library::open(&dir.join("captures"));
    let settings = Settings::load(&dir.join("settings.json"));
    let model = cx.new(|_| Model {
        settings,
        library,
        dir,
        shell: None,
        last: None,
        fresh: None,
        thumbs: HashMap::new(),
        thumb_room: THUMBS,
        thumb_clock: 0,
        windows: HashMap::new(),
    });
    cx.set_global(Handle(model.clone()));
    model
}

/// Changes the settings, saves them, and applies what works at once.
pub fn change(cx: &mut App, change: impl FnOnce(&mut Settings)) {
    model(cx).update(cx, |m, cx| {
        let before = m.settings.clone();
        change(&mut m.settings);
        if m.settings == before {
            return;
        }
        if let Err(err) = m.settings.save(&m.dir.join("settings.json")) {
            eprintln!("[capture] settings not saved: {err}");
        }
        if let Some(shell) = &mut m.shell {
            if m.settings.keys != before.keys {
                shell.listen(&m.settings.keys);
            }
            if m.settings.icon != before.icon {
                shell.show(m.settings.icon);
            }
        }
        cx.notify();
    });
}

pub fn log(what: &str, err: impl std::fmt::Display) {
    eprintln!("[capture] {what}: {err}");
}

// ── Windows ──────────────────────────────────────────

/// The display the pointer is on.
pub fn here() -> Display {
    display_at(native::pointer())
}

/// The display that shows `at`, else the primary one.
pub fn display_at(at: Pt) -> Display {
    let displays = eyes::displays();
    let first = displays.first().copied();
    displays
        .into_iter()
        .find(|d| d.r.contains(at))
        .or(first)
        .unwrap_or(Display {
            id: 0,
            r: rect(0., 0., 1440., 900.),
            k: 2.,
        })
}

/// A test run must not take the keyboard from the person.
fn may_focus() -> bool {
    #[cfg(debug_assertions)]
    if crate::probe::fake().is_some() {
        return false;
    }
    true
}

fn bounds(w: f32, h: f32) -> Option<WindowBounds> {
    Some(WindowBounds::Windowed(Bounds::new(
        point(px(0.), px(0.)),
        size(px(w), px(h)),
    )))
}

/// Opens the window for `key`, or brings the one there is to the front.
pub fn open_window<V: Render + 'static>(
    key: Key,
    title: &str,
    (w, h): (f32, f32),
    min: Option<(f32, f32)>,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static,
) -> Option<WindowHandle<V>> {
    close(&Key::Menu, cx);
    if let Some(open) = find::<V>(&key, cx) {
        if may_focus() {
            let _ = open.update(cx, |_, window, _| window.activate_window());
            cx.activate(true);
        }
        return Some(open);
    }
    let area = here().r;
    let (w, h) = (w.min(area.w - 32.), h.min(area.h - 72.));
    let options = WindowOptions {
        window_bounds: bounds(w, h),
        titlebar: Some(TitlebarOptions {
            title: Some(SharedString::from(title.to_string())),
            appears_transparent: true,
            traffic_light_position: Some(point(px(16.), px(19.))),
        }),
        is_resizable: min.is_some(),
        window_min_size: min.map(|(w, h)| size(px(w), px(h))),
        focus: may_focus(),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        native::color_match(window);
        let x = area.x + (area.w - w) / 2.;
        let y = area.y + ((area.h - h) / 2. + 8.).max(38.);
        native::set_frame(window, rect(x.round(), y.round(), w, h));
        if min.is_none() {
            native::fix_size(window);
        }
        cx.new(|cx| build(window, cx))
    });
    let handle = opened.map_err(|e| log("window", e)).ok()?;
    native::dock(true);
    model(cx).update(cx, |m, _| m.windows.insert(key, handle.into()));
    if may_focus() {
        cx.activate(true);
    }
    Some(handle)
}

/// Opens a small window without a frame at `at`, in the coordinates of
/// `Display::r`. `focus` lets it take keys without bringing the app forward.
pub fn open_pop<V: Render + 'static>(
    at: Rect,
    focus: bool,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static,
) -> Option<WindowHandle<V>> {
    let options = WindowOptions {
        window_bounds: bounds(at.w, at.h),
        titlebar: None,
        focus: focus && may_focus(),
        kind: WindowKind::PopUp,
        is_movable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        native::bare(window);
        native::color_match(window);
        native::set_frame(window, at);
        cx.new(|cx| build(window, cx))
    })
    .map_err(|e| log("window", e))
    .ok()
}

/// Whether a window with a title bar is open.
pub fn has_window(cx: &App) -> bool {
    let (open, m) = (cx.windows(), model(cx).read(cx));
    m.windows
        .iter()
        .any(|(key, w)| !matches!(key, Key::Menu | Key::Card) && open.contains(w))
}

pub fn keep(key: Key, window: AnyWindowHandle, cx: &mut App) {
    close(&key, cx);
    model(cx).update(cx, |m, _| m.windows.insert(key, window));
}

/// The open window for `key`.
pub fn find<V: 'static>(key: &Key, cx: &App) -> Option<WindowHandle<V>> {
    let window = *model(cx).read(cx).windows.get(key)?;
    cx.windows()
        .contains(&window)
        .then(|| window.downcast::<V>())
        .flatten()
}

pub fn close(key: &Key, cx: &mut App) -> bool {
    let window = model(cx).update(cx, |m, _| m.windows.remove(key));
    window.is_some_and(|w| w.update(cx, |_, window, _| window.remove_window()).is_ok())
}

// ── Taking ───────────────────────────────────────────

/// A capture as the background work leaves it.
struct Made {
    item: Item,
    picture: Bitmap,
    thumb: Bitmap,
}

/// Longest sides of a thumbnail, in pixels.
const THUMB: (f32, f32) = (560., 400.);
/// Thumbnails kept while no window asks for more.
const THUMBS: usize = 24;

fn thumbnail(p: Pix) -> Result<Bitmap, String> {
    let fit = (THUMB.0 / p.w as f32).min(THUMB.1 / p.h as f32).min(1.);
    // A long capture is shown by its top.
    if fit * (p.w as f32) < 200. && p.h > p.w * 2 {
        let top = p.crop(0, 0, p.w, p.w * 5 / 7);
        return thumbnail(top.pix());
    }
    pic::resize(p, (p.w as f32 * fit) as u32, (p.h as f32 * fit) as u32)
}

/// The finished picture and its pixels per point.
pub fn render(
    item: &Item,
    p: Pix,
    area: Option<Rect>,
    half: bool,
) -> Result<(Bitmap, f32), String> {
    let out = if half { item.k / 2. } else { item.k };
    let doc = match area {
        Some(crop) => Doc {
            crop,
            backdrop: None,
            ..item.doc.clone()
        },
        None => item.doc.clone(),
    };
    let untouched = doc == Doc::new(item.place.w, item.place.h) && !half;
    if untouched {
        return Ok((p.crop(0, 0, p.w, p.h), item.k));
    }
    draw::compose(p, item.k, item.radius, &doc, out).map(|b| (b, out))
}

/// Takes the picked area and does `how` with it. `frozen` is the display as
/// it was when the shortcut was pressed; without it the display is read now.
pub fn capture(
    kind: Kind,
    pick: Pick,
    frozen: Option<Shot>,
    blocks: Vec<Block>,
    how: How,
    cx: &mut App,
) {
    let model = model(cx);
    let (id, settings, paths) = {
        let m = model.read(cx);
        let id = match m.library.reserve() {
            Ok(id) => id,
            Err(err) => return failed("저장하지 못했습니다", &err, cx),
        };
        let paths = (m.library.picture(&id), m.library.thumb(&id));
        (id, m.settings.clone(), paths)
    };
    if kind == Kind::Image {
        model.update(cx, |m, _| m.last = Some(pick.clone()));
    }
    let work = cx.background_executor().spawn(async move {
        let (mut place, mut radius) = (pick.r, pick.radius);
        let mut shot = None;
        if let Some(id) = pick.window {
            // The window by itself, also where others cover it.
            match eyes::shoot_window(id, pick.display.k) {
                Ok(s) => shot = Some(s),
                Err(err) => log("window picture", err),
            }
        }
        if let (Some(s), true) = (&shot, settings.shadow) {
            const ROOM: f32 = 44.;
            shot = Some(s.with_shadow(pick.display.k, ROOM)?);
            place = place.grow(ROOM, ROOM);
            radius = 0.;
        }
        let k = pick.display.k;
        let mut picture = match shot {
            Some(s) => {
                let (w, h) = s.size();
                place.w = w as f32 / k;
                place.h = h as f32 / k;
                s.srgb(0, 0, w, h)?
            }
            None => {
                radius = 0.;
                let shot = match frozen {
                    Some(shot) => shot,
                    None => eyes::shoot(&pick.display, None, false)?,
                };
                let px = place.scale(k).round_out();
                shot.srgb(
                    px.x.max(0.) as u32,
                    px.y.max(0.) as u32,
                    px.w as u32,
                    px.h as u32,
                )?
            }
        };
        let area = place.shift(pick.display.r.x, pick.display.r.y);
        let mut item = Item::new(id, kind, pick.kind.label(), area, k);
        item.radius = radius;
        item.blocks = local_blocks(&blocks, place, pick.window);
        let png = pic::png(picture.pix(), k)?;
        if kind == Kind::Text {
            let read = ocr::in_turn(true, move || {
                let lines = ocr::read(picture.pix(), k);
                (picture, lines)
            });
            let lines;
            (picture, lines) = read.await?;
            item.lines = lines?;
            item.read = true;
            if !item.lines.is_empty() {
                system::copy_text(&prose(&item.lines, settings.join))?;
            }
        } else if how == How::Copy {
            if settings.half {
                let (small, k) = render(&item, picture.pix(), None, true)?;
                system::copy_png(&pic::png(small.pix(), k)?)?;
            } else {
                system::copy_png(&png)?;
            }
        }
        write_whole(&paths.0, &png)?;
        let thumb = thumbnail(picture.pix())?;
        write_whole(&paths.1, &pic::png(thumb.pix(), 2.)?)?;
        Ok::<_, String>(Made {
            item,
            picture,
            thumb,
        })
    });
    // Reading text takes a moment, and half a minute the very first time, while
    // macOS prepares its model.
    let waiting = Rc::new(Cell::new(kind == Kind::Text));
    let still = waiting.clone();
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(600))
            .await;
        if still.get() {
            let _ = cx.update(|cx| card::show(Card::busy("텍스트를 인식하고 있습니다"), cx));
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        let made = work.await;
        waiting.set(false);
        let _ = cx.update(|cx| match made {
            Ok(made) => arrive(made, how, cx),
            Err(err) => failed("캡처하지 못했습니다", &err, cx),
        });
    })
    .detach();
}

fn arrive(made: Made, how: How, cx: &mut App) {
    let model = model(cx);
    let (id, kind, empty) = (
        made.item.id.clone(),
        made.item.kind,
        made.item.lines.is_empty(),
    );
    if kind == Kind::Text && empty {
        model.update(cx, |m, _| {
            let _ = m.library.remove(&id);
        });
        return failed("인식된 텍스트가 없습니다", "", cx);
    }
    let picture = Arc::new(Picture::new(made.picture));
    model.update(cx, |m, cx| {
        if let Err(err) = m.library.add(made.item) {
            log("capture not saved", err);
        }
        m.set_thumb(&id, made.thumb, cx);
        m.fresh = Some((id.clone(), picture.clone()));
        cx.notify();
    });
    match how {
        How::Edit => editor::open(&id, cx),
        How::Pin => pin::open(&id, cx),
        How::File => save(&id, cx),
        How::Copy => card::show(Card::done(&id, "복사됨"), cx),
    }
    if kind == Kind::Image {
        read_text(id, picture, cx);
    }
}

/// Reads the text of a new picture, for the search and the editor.
pub fn read_text(id: String, picture: Arc<Picture>, cx: &mut App) {
    let Some(k) = model(cx).read(cx).library.get(&id).map(|i| i.k) else {
        return;
    };
    let work = ocr::in_turn(false, move || ocr::read(picture.pix(), k));
    cx.spawn(async move |cx| match work.await.and_then(|read| read) {
        Ok(lines) => {
            let _ = cx.update(|cx| {
                update(&id, cx, |item| {
                    item.lines = lines;
                    item.read = true;
                })
            });
        }
        Err(err) => log("text", err),
    })
    .detach();
}

/// Changes a capture and tells every window that shows it.
pub fn update(id: &str, cx: &mut App, change: impl FnOnce(&mut Item)) {
    model(cx).update(cx, |m, cx| {
        if let Err(err) = m.library.update(id, change) {
            log("capture not saved", err);
        }
        cx.notify();
    });
}

/// Adds a capture that is not a part of the frozen screen: a recording, a
/// joined picture, a color.
pub fn add(item: Item, picture: Option<Bitmap>, cx: &mut App) -> Option<Arc<Picture>> {
    let id = item.id.clone();
    let picture = picture.map(|b| Arc::new(Picture::new(b)));
    model(cx).update(cx, |m, cx| {
        if let Err(err) = m.library.add(item) {
            log("capture not saved", err);
        }
        if let Some(p) = &picture {
            m.fresh = Some((id, p.clone()));
        }
        cx.notify();
    });
    picture
}

pub fn take_color(color: u32, place: Rect, cx: &mut App) {
    let id = match model(cx).read(cx).library.reserve() {
        Ok(id) => id,
        Err(err) => return failed("저장하지 못했습니다", &err, cx),
    };
    let mut item = Item::new(id.clone(), Kind::Color, "색상", place, 1.);
    item.color = color;
    add(item, None, cx);
    copy(&id, cx);
}

/// 직전 영역 다시 찍기.
pub fn again(cx: &mut App) {
    if !eyes::allowed() {
        return start::open(cx);
    }
    let Some(pick) = model(cx).read(cx).last.clone() else {
        return overlay::open(overlay::Mode::Image, cx);
    };
    close(&Key::Menu, cx);
    if !eyes::displays().contains(&pick.display) {
        return overlay::open(overlay::Mode::Image, cx);
    }
    frame::open(&pick.display, pick.r, pick.radius, frame::Look::Flash, cx);
    let how = normal(cx);
    capture(Kind::Image, pick, None, Vec::new(), how, cx);
}

/// What the settings say to do right after an area is picked.
pub fn normal(cx: &App) -> How {
    match settings(cx).after {
        After::Copy => How::Copy,
        After::Edit => How::Edit,
    }
}

pub fn failed(message: &str, err: &str, cx: &mut App) {
    if !err.is_empty() {
        log(message, err);
    }
    card::show(Card::failed(message), cx);
}

// ── With a capture ───────────────────────────────────

/// The picture as captured, from memory or from disk.
pub fn picture(id: &str, cx: &App) -> Task<Result<Arc<Picture>, String>> {
    let m = model(cx).read(cx);
    if let Some((_, p)) = m.fresh.as_ref().filter(|(i, _)| i == id) {
        return Task::ready(Ok(p.clone()));
    }
    let path = m.library.picture(id);
    cx.background_executor()
        .spawn(async move { pic::open(&path).map(|b| Arc::new(Picture::new(b))) })
}

impl Model {
    /// A small picture of a capture; loads it when it is asked for first.
    pub fn thumb(&mut self, id: &str, cx: &mut Context<Self>) -> Option<Arc<Picture>> {
        self.thumb_clock += 1;
        if let Some(known) = self.thumbs.get_mut(id) {
            known.used = self.thumb_clock;
            return known.picture.clone();
        }
        let path = self.library.thumb(id);
        let work = cx
            .background_executor()
            .spawn(async move { pic::open(&path).map(|b| Arc::new(Picture::new(b))) });
        let name = id.to_string();
        let load = cx.spawn(async move |this, cx| match work.await {
            Ok(picture) => {
                let _ = this.update(cx, |m, cx| {
                    if let Some(thumb) = m.thumbs.get_mut(&name) {
                        thumb.picture = Some(picture);
                        cx.notify();
                    }
                });
            }
            Err(err) => log("thumbnail", err),
        });
        self.put_thumb(id, None, Some(load));
        None
    }

    pub fn set_thumb(&mut self, id: &str, thumb: Bitmap, cx: &mut Context<Self>) {
        self.put_thumb(id, Some(Arc::new(Picture::new(thumb))), None);
        cx.notify();
    }

    fn put_thumb(&mut self, id: &str, picture: Option<Arc<Picture>>, load: Option<Task<()>>) {
        self.thumb_clock += 1;
        let thumb = Thumb {
            picture,
            used: self.thumb_clock,
            _load: load,
        };
        self.thumbs.insert(id.into(), thumb);
        self.trim_thumbs();
    }

    /// Makes room for the thumbnails a window shows at once, or takes it back.
    pub fn keep_thumbs(&mut self, room: usize) {
        self.thumb_room = room.max(THUMBS);
        self.trim_thumbs();
    }

    /// Lets go of the thumbnails nobody asked for the longest.
    fn trim_thumbs(&mut self) {
        while self.thumbs.len() > self.thumb_room {
            let oldest = self.thumbs.iter().min_by_key(|(_, t)| t.used);
            let Some(id) = oldest.map(|(id, _)| id.clone()) else {
                return;
            };
            self.thumbs.remove(&id);
        }
    }

    /// Whether `picture` still is the thumbnail of `id`.
    pub fn has_thumb(&self, id: &str, picture: &Arc<Picture>) -> bool {
        let known = self.thumbs.get(id).and_then(|t| t.picture.as_ref());
        known.is_some_and(|p| Arc::ptr_eq(p, picture))
    }
}

/// Makes the small picture again after an edit.
pub fn refresh(id: &str, picture: Arc<Picture>, cx: &mut App) {
    let m = model(cx).read(cx);
    let Some(item) = m.library.get(id).cloned() else {
        return;
    };
    let path = m.library.thumb(id);
    let work = cx.background_executor().spawn(async move {
        let (whole, _) = render(&item, picture.pix(), None, false)?;
        let thumb = thumbnail(whole.pix())?;
        write_whole(&path, &pic::png(thumb.pix(), 2.)?)?;
        Ok::<_, String>(thumb)
    });
    let id = id.to_string();
    cx.spawn(async move |cx| match work.await {
        Ok(thumb) => {
            let _ = cx.update(|cx| model(cx).update(cx, |m, cx| m.set_thumb(&id, thumb, cx)));
        }
        Err(err) => log("thumbnail", err),
    })
    .detach();
}

/// The finished picture of a capture on disk.
fn finished(id: &str, cx: &App) -> Task<Result<(Bitmap, f32), String>> {
    let (picture, half) = (picture(id, cx), settings(cx).half);
    let item = model(cx).read(cx).library.get(id).cloned();
    cx.background_executor().spawn(async move {
        let item = item.ok_or("the capture is gone")?;
        render(&item, picture.await?.pix(), None, half)
    })
}

/// Runs a copy or save and says how it went on the card.
pub fn report(
    id: &str,
    done: &'static str,
    work: impl std::future::Future<Output = Result<(), String>> + 'static,
    cx: &mut App,
) {
    let id = id.to_string();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let result = work.await;
        let _ = cx.update(|cx| match result {
            Ok(()) => card::show(Card::done(&id, done), cx),
            Err(err) => failed("하지 못했습니다", &err, cx),
        });
    })
    .detach();
}

/// Copies a capture as what it is: text, a color, a movie file, a picture.
pub fn copy(id: &str, cx: &mut App) {
    let m = model(cx).read(cx);
    let Some(item) = m.library.get(id) else {
        return;
    };
    let now = match item.kind {
        Kind::Text => system::copy_text(&prose(&item.text(), m.settings.join)),
        Kind::Color => system::copy_text(&m.settings.color.write(item.color)),
        Kind::Record => return reel::export(id, false, cx),
        Kind::Image => {
            let picture = finished(id, cx);
            let work = cx.background_executor().spawn(async move {
                let (b, k) = picture.await?;
                system::copy_png(&pic::png(b.pix(), k)?)
            });
            return report(id, "복사됨", work, cx);
        }
    };
    report(id, "복사됨", std::future::ready(now), cx);
}

/// Where a file saved now goes.
pub fn new_file(settings: &Settings, ext: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(&settings.folder)
        .map_err(|e| format!("{}: {e}", settings.folder.display()))?;
    let name = settings.file_name(local(now_ms()), ext);
    Ok(free_path(&settings.folder, &name))
}

/// Writes a picture into the chosen folder.
pub fn write_picture(b: Pix, k: f32, settings: &Settings) -> Result<PathBuf, String> {
    let path = new_file(settings, settings.picture.ext())?;
    let data = match settings.picture {
        Format::Png => pic::png(b, k)?,
        Format::Jpeg => pic::jpeg(b)?,
    };
    std::fs::write(&path, data).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

pub fn save(id: &str, cx: &mut App) {
    let m = model(cx).read(cx);
    match m.library.get(id).map(|i| i.kind) {
        Some(Kind::Image | Kind::Text) => {}
        Some(Kind::Record) => return reel::export(id, true, cx),
        _ => return,
    }
    let (picture, settings) = (finished(id, cx), m.settings.clone());
    let work = cx.background_executor().spawn(async move {
        let (b, k) = picture.await?;
        write_picture(b.pix(), k, &settings).map(|_| ())
    });
    report(id, "저장됨", work, cx);
}

pub fn edit(id: &str, cx: &mut App) {
    close(&Key::Card, cx);
    close(&Key::Menu, cx);
    match model(cx).read(cx).library.get(id).map(|i| i.kind) {
        Some(Kind::Image | Kind::Text) => editor::open(id, cx),
        Some(Kind::Record) => reel::open(id, cx),
        Some(Kind::Color) => copy(id, cx),
        None => {}
    }
}

pub fn remove(id: &str, cx: &mut App) {
    close(&Key::Editor(id.into()), cx);
    let removed = model(cx).update(cx, |m, cx| {
        m.thumbs.remove(id);
        m.fresh.take_if(|(i, _)| i == id);
        cx.notify();
        m.library.remove(id)
    });
    if let Err(err) = removed {
        failed("삭제하지 못했습니다", &err, cx);
    }
}

/// Loads what is slow the first time, off the main thread.
pub fn warm_up(cx: &App) {
    cx.background_executor()
        .spawn(async {
            screen::warm_up();
            ax::trusted();
            windows::list();
            windows::text_lines(Pix::new(1, 1, &[255; 4]), 1.);
            let _ = ocr::in_turn(false, ocr::warm_up).await;
            if cfg!(debug_assertions) {
                log("ocr", "ready");
            }
        })
        .detach();
}

pub fn area(r: Rect) -> Bounds<Pixels> {
    Bounds::new(point(px(r.x), px(r.y)), size(px(r.w), px(r.h)))
}

/// For the tests: what the app thinks it is doing.
#[cfg(debug_assertions)]
pub fn describe(cx: &App) -> String {
    let m = model(cx).read(cx);
    let items: Vec<String> = m
        .library
        .items()
        .iter()
        .take(3)
        .map(|i| {
            format!(
                "{:?}:{}",
                i.kind,
                i.title(m.settings.color).replace('\n', "/")
            )
        })
        .collect();
    format!(
        "windows={} overlay=[{}] editor=[{}] captures={} {items:?} clipboard={}",
        cx.windows().len(),
        overlay::describe(cx),
        editor::describe(cx),
        m.library.items().len(),
        system::pasted()
    )
}
