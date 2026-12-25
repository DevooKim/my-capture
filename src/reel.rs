//! The window for a recording: plays it, trims it, makes a GIF or an MP4.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use core_foundation::base::TCFType;
use core_video::pixel_buffer::{CVPixelBuffer, CVPixelBufferRef};
use gpui::{
    canvas, div, fill, prelude::*, px, quad, App, BorderStyle, Bounds, ContentMask, Context,
    CursorStyle, Edges, Entity, FocusHandle, Hitbox, HitboxBehavior, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, SharedString, Task, Window,
};
use mccore::geom::{rect, Rect};
use mccore::library::Cut;
use mccore::mac::{movie, picture as pic, system};
use mccore::settings::{write_whole, Movie};
use mccore::time::local;

use crate::app::{self, area, open_window, Key};
use crate::frame::ring;
use crate::icons::Icon;
use crate::overlay::pressed;
use crate::picture::Picture;
use crate::theme::*;
use crate::widgets::*;

/// Frames in the film strip, and its height.
const FILM: usize = 14;
const STRIP: f32 = 56.;
/// Width of a trim handle.
const GRIP: f32 = 9.;
/// The shortest part that can be kept, in seconds.
const SHORTEST: f64 = 0.2;
/// The end itself is not a part of the movie any more.
const LAST: f64 = 0.001;
/// Height of everything below the movie.
const FOOT: f32 = 119.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grip {
    Start,
    End,
    Head,
}

struct Drag {
    grip: Grip,
    /// From the pointer to what it holds.
    off: f32,
    was_playing: bool,
}

struct Export {
    /// Percent, once the work has begun.
    part: Option<u32>,
    stop: Arc<AtomicBool>,
}

pub struct Reel {
    id: String,
    path: PathBuf,
    cut: Cut,
    /// Points at 100%, and pixels per point.
    full: (f32, f32),
    k: f32,
    /// Size of the movie file.
    bytes: u64,
    /// Expected size of the GIF.
    guess: Option<u64>,
    _guessing: Option<Task<()>>,
    player: Option<movie::Player>,
    /// The newest picture of the player, and the one on the screen.
    next: Option<CVPixelBuffer>,
    shown: Option<CVPixelBuffer>,
    /// Where the play head is, in seconds.
    at: f64,
    /// Where it was when the window was drawn while playing.
    drawn: f64,
    /// Which frame of the GIF is on the screen.
    step: i64,
    /// The first picture after starting over is still to come.
    wrapped: bool,
    ticking: bool,
    /// How long to look for the picture of a seek.
    until: Instant,
    film: Vec<Picture>,
    drag: Option<Drag>,
    export: Option<Export>,
    toast: Toast,
    focus: FocusHandle,
}

pub fn open(id: &str, cx: &mut App) {
    let library = &app::model(cx).read(cx).library;
    let Some(item) = library.get(id) else {
        return;
    };
    let Some(cut) = item.cut else {
        return;
    };
    let (path, full, k) = (library.movie(id), item.doc.size(), item.k);
    let size = (
        (full.0 + 160.).clamp(940., 1240.),
        (full.1 + 52. + 44. + 130.).clamp(580., 820.),
    );
    let (key, id) = (Key::Editor(id.into()), id.to_string());
    open_window(
        key,
        "녹화",
        size,
        Some((640., 420.)),
        cx,
        move |window, cx| Reel::new(id, path, cut, full, k, window, cx),
    );
}

fn word(to_folder: bool) -> &'static str {
    if to_folder {
        "저장됨"
    } else {
        "복사됨"
    }
}

/// Copies or saves a recording with the choices made for it.
pub fn export(id: &str, to_folder: bool, cx: &mut App) {
    let library = &app::model(cx).read(cx).library;
    let Some(cut) = library.get(id).and_then(|i| i.cut) else {
        return;
    };
    let work = send(id, cut, to_folder, |_| true, cx);
    app::report(id, word(to_folder), work, cx);
}

/// Makes the file in the background and hands it over.
fn send(
    id: &str,
    cut: Cut,
    to_folder: bool,
    progress: impl Fn(f32) -> bool + Send + 'static,
    cx: &App,
) -> Task<Result<(), String>> {
    let m = app::model(cx).read(cx);
    let (movie, settings) = (m.library.movie(id), m.settings.clone());
    let at = m.library.get(id).map_or(0, |i| i.at);
    cx.background_executor().spawn(async move {
        let name = settings.file_name(local(at), cut.format.ext());
        let file = make(&movie, &cut, &name, &progress)?;
        if !to_folder {
            return system::copy_file(&file);
        }
        let to = app::new_file(&settings, cut.format.ext())?;
        fs::copy(&file, &to).map(|_| ()).map_err(|e| {
            let _ = fs::remove_file(&to);
            format!("{}: {e}", to.display())
        })
    })
}

/// The file for these choices, made only once. It stays in the capture's
/// folder, because the clipboard only holds its path.
fn make(
    movie: &Path,
    cut: &Cut,
    name: &str,
    progress: &dyn Fn(f32) -> bool,
) -> Result<PathBuf, String> {
    // The window and the library may ask for the same file at once.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let fps = match cut.format {
        Movie::Gif => cut.fps,
        Movie::Mp4 => 0,
    };
    let folder = movie.with_file_name(format!(
        "{:.3}-{:.3}-{fps}-{:.0}",
        cut.a,
        cut.b,
        cut.scale * 100.
    ));
    let out = folder.join(name);
    if out.exists() {
        return Ok(out);
    }
    if !folder.exists() {
        // Not `create_dir_all`: a removed capture must stay removed.
        fs::create_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    let range = (cut.a, cut.b);
    let done = match cut.format {
        Movie::Gif => movie::export_gif(movie, &out, range, cut.fps, cut.scale, progress),
        Movie::Mp4 => movie::export_mp4(movie, &out, range, cut.scale, progress),
    };
    if done.is_err() {
        // Goes only when there is nothing in it.
        let _ = fs::remove_dir(&folder);
    }
    done.map(|()| out)
}

/// Makes the small picture from the middle of the kept part.
pub fn thumbnail(id: &str, cx: &mut App) {
    let library = &app::model(cx).read(cx).library;
    let Some(cut) = library.get(id).and_then(|i| i.cut) else {
        return;
    };
    let (movie, thumb) = (library.movie(id), library.thumb(id));
    let work = cx.background_executor().spawn(async move {
        let at = cut.a + (cut.b - cut.a) * 0.45;
        let picture = movie::frames(&movie, &[at], (560, 400))?.remove(0);
        write_whole(&thumb, &pic::png(picture.pix(), 2.)?)?;
        Ok::<_, String>(picture)
    });
    let id = id.to_string();
    cx.spawn(async move |cx| match work.await {
        Ok(picture) => {
            let _ =
                cx.update(|cx| app::model(cx).update(cx, |m, cx| m.set_thumb(&id, picture, cx)));
        }
        Err(err) => app::log("thumbnail", err),
    })
    .detach();
}

/// The left and right edge of the kept part on a strip `w` wide. Never
/// narrower than the two handles, however long the recording is.
fn kept(cut: &Cut, w: f32) -> (f32, f32) {
    const LEAST: f32 = 2. * GRIP + 4.;
    let x = |t: f64| (t / cut.secs) as f32 * w;
    let (l, r) = (x(cut.a), x(cut.b));
    if r - l >= LEAST {
        return (l, r);
    }
    let l = ((l + r - LEAST) / 2.).min(w - LEAST).max(0.);
    (l, l + LEAST)
}

/// What the pointer takes hold of.
fn grip(x: f32, (l, r): (f32, f32)) -> Grip {
    const NEAR: f32 = 12.;
    let left = x < (l + r) / 2.;
    if left && (x - l).abs() < NEAR {
        Grip::Start
    } else if !left && (x - r).abs() < NEAR {
        Grip::End
    } else {
        Grip::Head
    }
}

/// Which frame of a GIF that begins at `a` shows the moment `t`.
fn frame_at(t: f64, a: f64, fps: f64) -> i64 {
    ((t - a) * fps + 0.001).floor() as i64
}

fn bytes(n: u64) -> String {
    let kb = n as f64 / 1000.;
    if kb < 1000. {
        format!("{:.0} KB", kb.ceil())
    } else {
        format!("{:.1} MB", kb / 1000.)
    }
}

impl Reel {
    fn new(
        id: String,
        path: PathBuf,
        cut: Cut,
        full: (f32, f32),
        k: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Reel {
        let focus = cx.focus_handle();
        window.focus(&focus);

        let movie = path.clone();
        let look = cx.background_executor().spawn(async move {
            movie::info(&movie)?;
            fs::metadata(&movie)
                .map(|m| m.len())
                .map_err(|e| e.to_string())
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = look.await;
            let _ = this.update_in(cx, |r, window, cx| r.load(found, window, cx));
        })
        .detach();

        let movie = path.clone();
        let film = cx.background_executor().spawn(async move {
            let at: Vec<f64> = (0..FILM)
                .map(|i| cut.secs * (i as f64 + 0.5) / FILM as f64)
                .collect();
            // Large enough to cover a part of the strip at two pixels per point.
            let k = (200. / full.0).max(2. * STRIP / full.1);
            let size = ((full.0 * k).ceil() as u32, (full.1 * k).ceil() as u32);
            movie::frames(&movie, &at, size)
                .map(|f| f.into_iter().map(Picture::new).collect::<Vec<_>>())
        });
        cx.spawn(async move |this, cx| match film.await {
            Ok(film) => {
                let _ = this.update(cx, |r, cx| {
                    r.film = film;
                    cx.notify();
                });
            }
            Err(err) => app::log("film strip", err),
        })
        .detach();

        cx.on_release(move |r, cx| {
            if (r.cut.a, r.cut.b) != (cut.a, cut.b) {
                thumbnail(&r.id, cx);
            }
        })
        .detach();

        let mut reel = Reel {
            id,
            path,
            at: cut.a,
            cut,
            full,
            k,
            bytes: 0,
            guess: None,
            _guessing: None,
            player: None,
            next: None,
            shown: None,
            drawn: cut.a,
            step: -1,
            wrapped: false,
            ticking: false,
            until: Instant::now(),
            film: Vec::new(),
            drag: None,
            export: None,
            toast: Toast::default(),
            focus,
        };
        reel.weigh(cx);
        reel
    }

    fn load(&mut self, found: Result<u64, String>, window: &mut Window, cx: &mut Context<Self>) {
        let opened = found.and_then(|bytes| {
            self.bytes = bytes;
            movie::Player::open(&self.path, self.cut.a, self.cut.b)
        });
        match opened {
            Ok(mut player) => {
                player.mute(self.gif());
                player.seek(self.at);
                if self.drag.is_none() {
                    player.play();
                }
                self.player = Some(player);
                self.run(window, cx);
            }
            Err(err) => {
                app::log("recording", err);
                self.say("녹화를 열지 못했습니다", false, cx);
            }
        }
        cx.notify();
    }

    fn say(&mut self, text: &'static str, ok: bool, cx: &mut Context<Self>) {
        Toast::say(self, |r| &mut r.toast, text, ok, None, cx);
    }

    fn gif(&self) -> bool {
        self.cut.format == Movie::Gif
    }

    fn playing(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.playing())
    }

    // ── Playing ──────────────────────────────────────

    /// Looks for new pictures until there is nothing more to come.
    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ticking {
            self.ticking = true;
            // Not `cx.on_next_frame`: it would keep a closed window's movie playing.
            let this = cx.weak_entity();
            window.on_next_frame(move |window, cx| {
                let _ = this.update(cx, |r, cx| r.tick(window, cx));
            });
        }
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ticking = false;
        let gif = self.gif();
        let Some(player) = &mut self.player else {
            return;
        };
        let new = player.frame();
        let (playing, settled, at) = (player.playing(), player.settled(), player.time());
        let got = new.is_some();
        if let Some(p) = &new {
            let p = std::ptr::from_ref(&**p) as CVPixelBufferRef;
            // SAFETY: Both crates name the same system object; it is alive here.
            self.next = Some(unsafe { CVPixelBuffer::wrap_under_get_rule(p) });
        }
        if playing {
            self.at = at;
            let mut changed = false;
            let step = frame_at(at, self.cut.a, self.cut.fps as f64);
            self.wrapped |= step < self.step;
            // A GIF holds each picture until the next one is due.
            if !gif || step > self.step || self.wrapped && settled {
                self.shown = self.next.clone();
                self.wrapped &= step <= self.step && !got;
                changed = gif || got;
            }
            self.step = step;
            // Otherwise only the play head moves, half a point or more.
            if changed || (at - self.drawn).abs() > self.cut.secs / 2000. {
                self.drawn = at;
                cx.notify();
            }
        } else if got {
            self.shown = self.next.clone();
            cx.notify();
        }
        if playing || !settled || !got && Instant::now() < self.until {
            self.run(window, cx);
        }
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(player) = &mut self.player else {
            return;
        };
        if player.playing() {
            let at = player.time();
            return self.go(at, window, cx);
        }
        self.step = -1;
        player.play();
        self.run(window, cx);
        cx.notify();
    }

    /// Stands still at a moment, showing what the file will show there.
    fn go(&mut self, at: f64, window: &mut Window, cx: &mut Context<Self>) {
        let (a, fps) = (self.cut.a, self.cut.fps as f64);
        self.at = at.min(self.cut.b - LAST).max(a);
        let picture = if self.gif() {
            a + frame_at(self.at, a, fps) as f64 / fps
        } else {
            self.at
        };
        if let Some(player) = &mut self.player {
            player.pause();
            player.seek(picture);
            self.until = Instant::now() + Duration::from_millis(400);
            self.run(window, cx);
        }
        cx.notify();
    }

    fn step(&mut self, by: i64, window: &mut Window, cx: &mut Context<Self>) {
        // The recorder takes up to 60 pictures a second.
        let fps = if self.gif() { self.cut.fps as f64 } else { 60. };
        let to = frame_at(self.at, self.cut.a, fps) + by;
        self.go(self.cut.a + to as f64 / fps, window, cx);
    }

    // ── Choosing ─────────────────────────────────────

    fn choose(
        &mut self,
        change: impl FnOnce(&mut Cut),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        change(&mut self.cut);
        let gif = self.gif();
        if let Some(player) = &mut self.player {
            player.mute(gif);
        }
        self.step = -1;
        if !self.playing() {
            self.go(self.at, window, cx);
        }
        self.save(cx);
        self.weigh(cx);
        cx.notify();
    }

    fn save(&self, cx: &mut Context<Self>) {
        let cut = self.cut;
        app::update(&self.id, cx, |item| item.cut = Some(cut));
    }

    /// Finds out how large the GIF gets, once the choices rest.
    fn weigh(&mut self, cx: &mut Context<Self>) {
        self.guess = None;
        if !self.gif() {
            self._guessing = None;
            return;
        }
        let (path, cut) = (self.path.clone(), self.cut);
        self._guessing = Some(cx.spawn(async move |this, cx| {
            let background = cx.background_executor();
            background.timer(Duration::from_millis(250)).await;
            let work = background
                .spawn(async move { movie::guess_gif(&path, (cut.a, cut.b), cut.fps, cut.scale) });
            match work.await {
                Ok(guess) => {
                    let _ = this.update(cx, |r, cx| {
                        r.guess = Some(guess);
                        cx.notify();
                    });
                }
                Err(err) => app::log("size", err),
            }
        }));
    }

    /// Bytes of the file to come.
    fn size(&self) -> Option<u64> {
        if self.gif() {
            return self.guess;
        }
        let part = (self.cut.b - self.cut.a) / self.cut.secs * (self.cut.scale as f64).powi(2);
        (self.bytes > 0).then_some((self.bytes as f64 * part) as u64)
    }

    fn sum(&self) -> String {
        // As `export_gif` and `export_mp4` round.
        let side = |points: f32| {
            let n = (points * self.k).round() * self.cut.scale;
            if self.gif() {
                n.round().max(1.)
            } else {
                (n / 2.).round().max(1.) * 2.
            }
        };
        let mut out = format!(
            "{:.1}초 · {} × {}",
            self.cut.b - self.cut.a,
            side(self.full.0),
            side(self.full.1)
        );
        if let Some(n) = self.size() {
            out += &format!(" · 약 {}", bytes(n));
        }
        out
    }

    // ── The strip ────────────────────────────────────

    fn press(&mut self, x: f32, w: f32, window: &mut Window, cx: &mut Context<Self>) {
        let grip = grip(x, kept(&self.cut, w));
        let held = |t: f64| (t / self.cut.secs) as f32 * w - x;
        self.drag = Some(Drag {
            grip,
            off: match grip {
                Grip::Start => held(self.cut.a),
                Grip::End => held(self.cut.b),
                Grip::Head => 0.,
            },
            was_playing: self.playing(),
        });
        self.pull(x, w, window, cx);
    }

    fn pull(&mut self, x: f32, w: f32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Drag { grip, off, .. }) = self.drag else {
            return;
        };
        let (before, cut) = (self.cut, &mut self.cut);
        let to = ((x + off) / w).clamp(0., 1.) as f64 * cut.secs;
        let at = match grip {
            Grip::Start => {
                cut.a = to.min(cut.b - SHORTEST).max(0.);
                cut.a
            }
            Grip::End => {
                cut.b = to.max(cut.a + SHORTEST).min(cut.secs);
                cut.b
            }
            Grip::Head => to,
        };
        if *cut != before {
            if let Some(player) = &mut self.player {
                player.set_range(cut.a, cut.b);
            }
            self.weigh(cx);
        }
        self.go(at, window, cx);
    }

    fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if drag.grip != Grip::Head {
            self.save(cx);
            if drag.was_playing {
                self.toggle(window, cx);
            }
        }
        cx.notify();
    }

    // ── Exporting ────────────────────────────────────

    fn export(&mut self, to_folder: bool, cx: &mut Context<Self>) {
        if self.export.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (tell, parts) = async_channel::unbounded();
        let (stopped, last) = (stop.clone(), Cell::new(0));
        let progress = move |part: f32| {
            let part = (part * 100.) as u32;
            if last.replace(part) != part {
                let _ = tell.try_send(part);
            }
            !stopped.load(Ordering::Relaxed)
        };
        let work = send(&self.id, self.cut, to_folder, progress, cx);
        self.export = Some(Export {
            part: None,
            stop: stop.clone(),
        });
        let id = self.id.clone();
        cx.spawn(async move |this, cx| {
            while let Ok(part) = parts.recv().await {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let _ = this.update(cx, |r, cx| {
                    if let Some(e) = &mut r.export {
                        e.part = Some(part);
                    }
                    cx.notify();
                });
            }
            let done = work.await;
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let told = this.update(cx, |r, cx| {
                r.export = None;
                match &done {
                    Ok(()) => r.say(word(to_folder), true, cx),
                    Err(err) => {
                        app::log("export", err);
                        let failed = if to_folder {
                            "저장하지 못했습니다"
                        } else {
                            "복사하지 못했습니다"
                        };
                        r.say(failed, false, cx);
                    }
                }
            });
            // The window was closed meanwhile; the file was still wanted.
            if told.is_err() {
                let _ =
                    cx.update(|cx| app::report(&id, word(to_folder), std::future::ready(done), cx));
            }
        })
        .detach();
        cx.notify();
    }

    /// Whether there was something to cancel.
    fn cancel(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(export) = self.export.take() else {
            return false;
        };
        export.stop.store(true, Ordering::Relaxed);
        cx.notify();
        true
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match pressed(&e.keystroke).as_str() {
            "space" if !e.is_held => self.toggle(window, cx),
            "left" => self.step(-1, window, cx),
            "right" => self.step(1, window, cx),
            "cmd-c" => self.export(false, cx),
            "cmd-s" => self.export(true, cx),
            "escape" if !self.cancel(cx) => window.remove_window(),
            _ => {}
        }
    }

    // ── Drawing ──────────────────────────────────────

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.export.is_some();
        header(false)
            .child(title("녹화"))
            .child(div().flex_1())
            .child(segments(
                "format",
                [
                    (Movie::Gif, "GIF".into(), ""),
                    (Movie::Mp4, "MP4".into(), ""),
                ],
                self.cut.format,
                self.pick(cx, |c, v| c.format = v),
            ))
            .child(sep())
            .child(
                icon_button(
                    "save",
                    Icon::Save,
                    if busy { Look::Disabled } else { Look::Plain },
                )
                .tooltip(tip("저장", "cmd-s"))
                .on_click(cx.listener(|r, _, _, cx| r.export(true, cx))),
            )
            .child(
                button("copy", Tone::Ink)
                    .ml(px(2.))
                    .when(busy, |b| b.opacity(0.4))
                    .child("복사")
                    .child(key("cmd-c", 0x666666))
                    .on_click(cx.listener(|r, _, _, cx| r.export(false, cx))),
            )
    }

    /// What a click on one of a few choices does.
    fn pick<T: 'static>(
        &self,
        cx: &mut Context<Self>,
        set: fn(&mut Cut, T),
    ) -> impl Fn(T, &mut Window, &mut App) + Clone + 'static {
        let view = cx.entity();
        move |v, window, cx| view.update(cx, |r, cx| r.choose(|c| set(c, v), window, cx))
    }

    fn stage(&self) -> impl IntoElement {
        let (picture, (w, h)) = (self.shown.clone(), self.full);
        div().flex_1().min_h_0().bg(c(WELL)).child(
            canvas(
                |_, _, _| (),
                move |all, _, window, _| {
                    let Some(picture) = picture else {
                        return;
                    };
                    const EDGE: f32 = 36.;
                    let all = of(all).grow(-EDGE, -EDGE);
                    let fit = (all.w / w).min(all.h / h).min(1.);
                    if fit <= 0. {
                        return;
                    }
                    // Whole pixels, or every line gets blurred.
                    let k = window.scale_factor();
                    let snap = |v: f32| (v * k).round() / k;
                    let (w, h) = (snap(w * fit), snap(h * fit));
                    let at = rect(
                        snap(all.x + (all.w - w) / 2.),
                        snap(all.y + (all.h - h) / 2.),
                        w,
                        h,
                    );
                    ring(at, 0., 0.5, 1., ca(LINE).into(), window);
                    window.paint_surface(area(at), picture);
                },
            )
            .size_full(),
        )
    }

    fn strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (view, painted) = (cx.entity(), cx.entity());
        canvas(
            move |all, window, cx| {
                let r = of(all);
                let (left, right) = kept(&view.read(cx).cut, r.w);
                let mut hit = |x: f32, w: f32| {
                    window.insert_hitbox(area(rect(r.x + x, r.y, w, r.h)), HitboxBehavior::Normal)
                };
                [hit(0., r.w), hit(left, GRIP), hit(right - GRIP, GRIP)]
            },
            move |all, hits, window, cx| {
                painted.read(cx).paint_strip(of(all), window);
                listen(painted, of(all), hits, window);
            },
        )
        .w_full()
        .h(px(STRIP))
    }

    fn paint_strip(&self, r: Rect, window: &mut Window) {
        window.paint_quad(fill(area(r), c(WELL)));
        let edge = |i: usize| (r.w * i as f32 / FILM as f32).round();
        for (i, p) in self.film.iter().enumerate() {
            let cell = rect(r.x + edge(i), r.y, edge(i + 1) - edge(i), r.h);
            let k = (cell.w / p.w as f32).max(cell.h / p.h as f32);
            let (w, h) = (p.w as f32 * k, p.h as f32 * k);
            let mid = cell.center();
            let to = area(rect(mid.x - w / 2., mid.y - h / 2., w, h));
            let mask = ContentMask { bounds: area(cell) };
            window.with_content_mask(Some(mask), |window| p.paint(to, px(0.), window));
        }
        let (left, right) = kept(&self.cut, r.w);
        for (x, w) in [(0., left), (right, r.w - right)] {
            let cut = area(rect(r.x + x, r.y, w, r.h));
            window.paint_quad(fill(cut, alpha(WELL, 0.76)));
        }
        window.paint_quad(quad(
            area(rect(r.x + left, r.y, right - left, r.h)),
            px(RADIUS),
            gpui::transparent_black(),
            Edges {
                top: px(2.),
                bottom: px(2.),
                left: px(GRIP),
                right: px(GRIP),
            },
            c(INK),
            BorderStyle::Solid,
        ));
        for x in [left + 3.5, right - 5.5] {
            let mark = area(rect(r.x + x, r.y + 20., 2., 16.));
            window.paint_quad(fill(mark, c(0x777777)).corner_radii(px(1.)));
        }
        let x = ((self.at / self.cut.secs) as f32 * r.w).clamp(1., r.w - 1.);
        let head = rect(r.x + x - 1., r.y + 2., 2., r.h - 4.);
        window.paint_quad(fill(area(head.grow(1., 1.)), alpha(0, 0.45)));
        window.paint_quad(fill(area(head), c(INK)));
        // GPUI cannot round what is inside; this covers the square corners.
        ring(r, RADIUS, 2., 4., c(BG).into(), window);
    }

    fn foot(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (icon, name) = if self.playing() {
            (Icon::Pause, "일시 정지")
        } else {
            (Icon::Play, "재생")
        };
        let label = |s: &'static str| SharedString::from(s);
        div()
            .flex_none()
            .h(px(FOOT))
            .flex()
            .flex_col()
            .gap(px(8.))
            .px(px(12.))
            .pt(px(12.))
            .border_t_1()
            .border_color(ca(LINE))
            .child(self.strip(cx))
            .child(
                row()
                    .child(
                        icon_button("play", icon, Look::Plain)
                            .tooltip(tip(name, "space"))
                            .on_click(cx.listener(|r, _, window, cx| r.toggle(window, cx))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(6.))
                            .truncate()
                            .font(numbers())
                            .text_color(c(MUTED))
                            .child(self.sum()),
                    )
                    // An MP4 keeps every picture there is.
                    .when(self.gif(), |d| {
                        d.child(segments(
                            "fps",
                            [
                                (10, label("10"), ""),
                                (15, label("15"), ""),
                                (30, label("30 fps"), ""),
                            ],
                            self.cut.fps,
                            self.pick(cx, |c, v| c.fps = v),
                        ))
                    })
                    .child(segments(
                        "scale",
                        [(1., label("100%"), ""), (0.5, label("50%"), "")],
                        self.cut.scale,
                        self.pick(cx, |c, v| c.scale = v),
                    )),
            )
    }

    fn progress(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let part = self.export.as_ref()?.part?;
        const WIDTH: f32 = 160.;
        let bar = div()
            .w(px(WIDTH))
            .h(px(4.))
            .rounded_full()
            .bg(ca(ON))
            .child(
                div()
                    .w(px(WIDTH * part as f32 / 100.))
                    .h_full()
                    .rounded_full()
                    .bg(c(INK)),
            );
        Some(
            div()
                .absolute()
                .bottom(px(FOOT + 16.))
                .w_full()
                .flex()
                .justify_center()
                .child(
                    pop().child(
                        row()
                            .gap(px(12.))
                            .pl(px(8.))
                            .child(bar)
                            .child(div().w(px(38.)).text_right().child(format!("{part}%")))
                            .child(
                                button("cancel", Tone::Plain)
                                    .child("취소")
                                    .child(key("escape", FAINT))
                                    .on_click(cx.listener(|r, _, _, cx| {
                                        r.cancel(cx);
                                    })),
                            ),
                    ),
                ),
        )
    }
}

/// Follows the pointer on the strip, and everywhere once it holds something.
fn listen(view: Entity<Reel>, r: Rect, hits: [Hitbox; 3], window: &mut Window) {
    let [strip, start, end] = hits;
    window.set_cursor_style(CursorStyle::ResizeLeftRight, &start);
    window.set_cursor_style(CursorStyle::ResizeLeftRight, &end);
    let reel = view.clone();
    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
        if phase.bubble() && e.button == MouseButton::Left && strip.is_hovered(window) {
            let x = f32::from(e.position.x) - r.x;
            reel.update(cx, |v, cx| v.press(x, r.w, window, cx));
        }
    });
    let reel = view.clone();
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
        if phase.bubble() && reel.read(cx).drag.is_some() {
            let x = f32::from(e.position.x) - r.x;
            reel.update(cx, |v, cx| {
                if e.dragging() {
                    v.pull(x, r.w, window, cx);
                } else {
                    v.release(window, cx);
                }
            });
        }
    });
    window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
        if phase.bubble() {
            view.update(cx, |v, cx| v.release(window, cx));
        }
    });
}

fn of(b: Bounds<Pixels>) -> Rect {
    rect(
        b.origin.x.into(),
        b.origin.y.into(),
        b.size.width.into(),
        b.size.height.into(),
    )
}

impl Render for Reel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        page()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(c(BG))
            .child(self.header(cx))
            .child(self.stage())
            .child(self.foot(cx))
            .children(self.progress(cx))
            .children(self.toast.view(FOOT + 16.))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(secs: f64, a: f64, b: f64) -> Cut {
        Cut {
            secs,
            a,
            b,
            fps: 15,
            scale: 1.,
            format: Movie::Gif,
        }
    }

    #[test]
    fn both_handles_can_be_taken() {
        let edges = kept(&cut(4., 1., 3.), 800.);
        assert_eq!(edges, (200., 600.));
        assert_eq!(grip(205., edges), Grip::Start);
        assert_eq!(grip(591., edges), Grip::End);
        assert_eq!(grip(400., edges), Grip::Head);
        assert_eq!(grip(20., edges), Grip::Head);
        // A short part of a long recording, in the middle and at both ends.
        for (a, b) in [(300., 300.2), (0., 0.2), (599.8, 600.)] {
            let (l, r) = kept(&cut(600., a, b), 800.);
            assert!(l >= 0. && r <= 800. && r - l >= 2. * GRIP);
            assert_eq!(grip(l + 4., (l, r)), Grip::Start);
            assert_eq!(grip(r - 4., (l, r)), Grip::End);
        }
    }

    #[test]
    fn a_moment_belongs_to_the_frame_that_began_last() {
        assert_eq!(frame_at(1., 1., 10.), 0);
        assert_eq!(frame_at(1.0999, 1., 10.), 1);
        assert_eq!(frame_at(1.05, 1., 10.), 0);
        // Stepping there and back stays on the grid.
        for i in 0..100 {
            let t = 0.37 + i as f64 / 15.;
            assert_eq!(frame_at(t, 0.37, 15.), i);
        }
    }

    #[test]
    fn writes_sizes() {
        assert_eq!(bytes(542_100), "543 KB");
        assert_eq!(bytes(1), "1 KB");
        assert_eq!(bytes(2_122_503), "2.1 MB");
    }
}
