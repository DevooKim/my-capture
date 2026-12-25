//! A running recording: the red border, the clock and the stop button.

use std::time::{Duration, Instant};

use gpui::{div, prelude::*, px, App, Context, Global, Task, Window, WindowHandle};
use mccore::library::{Cut, Item, Kind};
use mccore::mac::movie;
use mccore::mac::record::Options;
use mccore::mac::system;
use mccore::settings::Movie;

use crate::app::{self, open_pop, Pick};
use crate::eyes::{self, Recording};
use crate::frame::{self, Frame, Look};
use crate::reel;
use crate::theme::*;
use crate::widgets::*;

/// There is at most one.
struct Running {
    id: String,
    pick: Pick,
    /// None until macOS delivers the first frame.
    recorder: Option<Recording>,
    frame: Option<WindowHandle<Frame>>,
    bar: Option<WindowHandle<Bar>>,
}

#[derive(Default)]
struct State(Option<Running>);
impl Global for State {}

pub fn busy(cx: &App) -> bool {
    cx.try_global::<State>().is_some_and(|s| s.0.is_some())
}

/// Turning the microphone on asks macOS for it, or opens its settings when it
/// was refused before.
pub fn toggle_mic(cx: &mut App) {
    let on = !app::settings(cx).mic;
    if on && !system::ask_microphone() {
        return system::open_privacy(system::Privacy::Microphone);
    }
    app::change(cx, |s| s.mic = on);
}

pub fn start(pick: Pick, cx: &mut App) {
    if busy(cx) {
        return;
    }
    let model = app::model(cx);
    let (id, out) = {
        let library = &model.read(cx).library;
        match library.reserve() {
            Ok(id) => (id.clone(), library.movie(&id)),
            Err(err) => return app::failed("저장하지 못했습니다", &err, cx),
        }
    };
    let s = app::settings(cx);
    if s.mic && !system::ask_microphone() {
        forget(&id, cx);
        system::open_privacy(system::Privacy::Microphone);
        return app::failed("마이크 권한이 필요합니다", "", cx);
    }
    let options = Options {
        display: pick.display.id,
        area: pick.r,
        scale: pick.display.k,
        sound: s.sound,
        mic: s.mic,
        out,
    };
    let frame = frame::open(&pick.display, pick.r, pick.radius, Look::Live(REC), cx);
    let screen = pick.display.r;
    let at = frame::beside(pick.r, (188., 46.), screen).shift(screen.x, screen.y);
    let bar = open_pop(at, false, cx, |_, _| Bar::default());
    cx.set_global(State(Some(Running {
        id: id.clone(),
        pick,
        recorder: None,
        frame,
        bar,
    })));
    if let Some(shell) = &model.read(cx).shell {
        shell.recording(true);
    }
    let work = cx
        .background_executor()
        .spawn(async move { eyes::record(&options) });
    cx.spawn(async move |cx| {
        let started = work.await;
        let _ = cx.update(|cx| {
            let running = cx.global_mut::<State>().0.as_mut();
            // Another one, or none, when this was stopped before its first frame.
            let running = running.filter(|r| r.id == id);
            match (started, running) {
                (Ok(recorder), Some(running)) => {
                    running.recorder = Some(recorder);
                    if let Some(bar) = running.bar {
                        let _ = bar.update(cx, |b, _, cx| b.start(cx));
                    }
                }
                (Ok(recorder), None) => discard(id, recorder, cx),
                (Err(err), running) => {
                    if running.is_some() {
                        end(cx);
                        app::failed("녹화를 시작하지 못했습니다", &err, cx);
                    } else {
                        app::log("recording", err);
                    }
                    forget(&id, cx);
                }
            }
        });
    })
    .detach();
}

/// Ends a recording nobody wants and takes its folder away.
fn discard(id: String, recorder: Recording, cx: &mut App) {
    let work = cx
        .background_executor()
        .spawn(async move { recorder.stop() });
    cx.spawn(async move |cx| {
        if let Err(err) = work.await {
            app::log("recording", err);
        }
        let _ = cx.update(|cx| forget(&id, cx));
    })
    .detach();
}

/// Removes the folder of a recording that came to nothing.
fn forget(id: &str, cx: &mut App) {
    let removed = app::model(cx).update(cx, |m, _| m.library.remove(id));
    if let Err(err) = removed {
        app::log("recording not removed", err);
    }
}

/// Takes the border, the bar and the red icon away.
fn end(cx: &mut App) -> Option<Running> {
    let running = cx.default_global::<State>().0.take()?;
    if let Some(w) = running.frame {
        let _ = w.update(cx, |_, window, _| window.remove_window());
    }
    if let Some(w) = running.bar {
        let _ = w.update(cx, |_, window, _| window.remove_window());
    }
    if let Some(shell) = &app::model(cx).read(cx).shell {
        shell.recording(false);
    }
    Some(running)
}

pub fn stop(cx: &mut App) {
    let Some(Running {
        id, pick, recorder, ..
    }) = end(cx)
    else {
        return;
    };
    // Before the first frame there is nothing to keep; `start` clears up.
    let Some(recorder) = recorder else {
        return;
    };
    let path = app::model(cx).read(cx).library.movie(&id);
    let work = cx.background_executor().spawn(async move {
        recorder.stop()?;
        movie::info(&path)
    });
    cx.spawn(async move |cx| {
        let done = work.await;
        let _ = cx.update(|cx| match done {
            Ok(info) => {
                let s = app::settings(cx);
                let k = pick.display.k;
                let mut place = pick.r.shift(pick.display.r.x, pick.display.r.y);
                // The movie has even numbers of pixels.
                (place.w, place.h) = (info.w as f32 / k, info.h as f32 / k);
                let mut item = Item::new(id.clone(), Kind::Record, pick.kind.label(), place, k);
                item.cut = Some(Cut {
                    secs: info.secs,
                    a: 0.,
                    b: info.secs,
                    fps: s.fps,
                    scale: 1.,
                    // A GIF has no sound.
                    format: if info.sound { Movie::Mp4 } else { s.movie },
                });
                app::add(item, None, cx);
                reel::thumbnail(&id, cx);
                reel::open(&id, cx);
            }
            Err(err) => {
                forget(&id, cx);
                app::failed("녹화를 저장하지 못했습니다", &err, cx);
            }
        });
    })
    .detach();
}

/// The clock and the stop button.
#[derive(Default)]
pub struct Bar {
    since: Option<Instant>,
    _tick: Option<Task<()>>,
}

impl Bar {
    fn start(&mut self, cx: &mut Context<Self>) {
        self.since = Some(Instant::now());
        self._tick = Some(cx.spawn(async move |this, cx| {
            while this.update(cx, |_, cx| cx.notify()).is_ok() {
                let over = cx.update_global(|s: &mut State, _| {
                    let recorder = s.0.as_mut().and_then(|r| r.recorder.as_mut());
                    recorder.is_some_and(Recording::over)
                });
                if over.unwrap_or(false) {
                    // Ends this task too, with the bar's window.
                    let _ = cx.update(|cx| cx.defer(stop));
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
        }));
    }
}

impl Render for Bar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let secs = self.since.map_or(0., |s| s.elapsed().as_secs_f32());
        let clock = format!("{}:{:04.1}", secs as u32 / 60, secs % 60.);
        let stop_key = app::settings(cx)
            .keys
            .get(mccore::keys::Act::Record)
            .to_string();
        base(div()).size_full().child(
            pop().size_full().shadow_none().child(
                row()
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .items_center()
                            .gap(px(8.))
                            .px(px(8.))
                            .child(div().size(px(10.)).rounded_full().bg(c(REC)))
                            .child(div().font(numbers()).child(clock)),
                    )
                    .child(
                        button("stop", Tone::Ink)
                            .child("정지")
                            .child(key(&stop_key, 0x666666))
                            .on_click(|_, _, cx| cx.defer(stop)),
                    ),
            ),
        )
    }
}
