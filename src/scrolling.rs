//! Capturing something longer than the screen: the area is scrolled, pictured
//! over and over, and the pictures are joined.

use std::sync::Arc;
use std::time::Duration;

use gpui::{canvas, div, prelude::*, px, App, Context, Global, Window, WindowHandle};
use mccore::bitmap::Bitmap;
use mccore::geom::rect;
use mccore::library::{Item, Kind};
use mccore::mac::system;
use mccore::settings::write_whole;
use mccore::stitch::{Step, Stitcher};

use crate::app::{self, open_pop, Pick};
use crate::frame::{self, Frame, Look};
use crate::picture::Picture;
use crate::theme::*;
use crate::widgets::*;
use crate::{editor, eyes, native};

struct Running {
    /// Dropping it ends the loop.
    stop: async_channel::Sender<()>,
}

#[derive(Default)]
struct State(Option<Running>);
impl Global for State {}

pub fn busy(cx: &App) -> bool {
    cx.try_global::<State>().is_some_and(|s| s.0.is_some())
}

/// Pictures without news that mean the end was reached.
const QUIET: u32 = 5;
/// Width of the preview strip, in points.
const STRIP: f32 = 120.;

pub fn start(pick: Pick, cx: &mut App) {
    if busy(cx) {
        return;
    }
    let (stop, stopped) = async_channel::bounded::<()>(1);
    cx.set_global(State(Some(Running { stop })));
    let screen = pick.display.r;
    let local = rect(0., 0., screen.w, screen.h);
    let auto = system::may_scroll();
    let frame = frame::open(&pick.display, pick.r, pick.radius, Look::Live(GUIDE), cx);
    let width = if auto { 156. } else { 292. };
    let at = frame::beside(pick.r, (width, 46.), local).shift(screen.x, screen.y);
    let bar = open_pop(at, false, cx, move |_, _| Bar { rows: 0., auto });
    let room = STRIP + 12.;
    let right = pick.r.right() + 24.;
    let x = if right + room < screen.w {
        Some(right)
    } else if pick.r.x > room + 24. {
        Some(pick.r.x - 24. - room)
    } else {
        None
    };
    let strip = x.and_then(|x| {
        let h = pick.r.h.min(screen.h - pick.r.y - 40.).max(120.);
        let at = rect(screen.x + x, screen.y + pick.r.y, room, h);
        open_pop(at, false, cx, |_, _| Strip { picture: None })
    });
    let windows = Windows { frame, bar, strip };
    let pointer = native::pointer();
    cx.spawn(async move |cx| {
        let joined = run(&pick, auto, &stopped, &windows, cx).await;
        let _ = cx.update(|cx| {
            windows.close(cx);
            cx.global_mut::<State>().0 = None;
            if auto {
                system::move_pointer(pointer);
            }
            match joined {
                Ok(b) => finish(pick, b, cx),
                Err(err) => app::failed("스크롤을 캡처하지 못했습니다", &err, cx),
            }
        });
    })
    .detach();
}

pub fn stop(cx: &mut App) {
    if let Some(running) = cx.try_global::<State>().and_then(|s| s.0.as_ref()) {
        let _ = running.stop.try_send(());
    }
}

struct Windows {
    frame: Option<WindowHandle<Frame>>,
    bar: Option<WindowHandle<Bar>>,
    strip: Option<WindowHandle<Strip>>,
}

impl Windows {
    fn close(&self, cx: &mut App) {
        if let Some(w) = self.frame {
            let _ = w.update(cx, |_, window, _| window.remove_window());
        }
        if let Some(w) = self.bar {
            let _ = w.update(cx, |_, window, _| window.remove_window());
        }
        if let Some(w) = self.strip {
            let _ = w.update(cx, |_, window, _| window.remove_window());
        }
    }
}

async fn run(
    pick: &Pick,
    auto: bool,
    stopped: &async_channel::Receiver<()>,
    windows: &Windows,
    cx: &mut gpui::AsyncApp,
) -> Result<Bitmap, String> {
    let (display, area) = (pick.display, pick.r);
    let shoot = move || {
        let shot = eyes::shoot(&display, Some(area), true)?;
        let (w, h) = shot.size();
        shot.srgb(0, 0, w, h)
    };
    let work = cx.background_executor().clone();
    let first = work.spawn(async move { shoot() }).await?;
    let mut stitcher = Stitcher::new(first);
    if auto {
        // The wheel goes to what is under the pointer.
        let mid = area.shift(display.r.x, display.r.y).center();
        system::move_pointer(mid);
    }
    let (mut quiet, mut lost) = (0, 0);
    while stopped.is_empty() && !stopped.is_closed() {
        if auto {
            // Two thirds of the area, so that neighbours overlap enough. After
            // losing the place, back up a little.
            let step = if lost > 0 { -area.h / 3. } else { area.h * 0.6 };
            system::scroll(step as i32);
            work.timer(Duration::from_millis(180)).await;
        } else {
            work.timer(Duration::from_millis(40)).await;
        }
        let strip = STRIP * display.k;
        let high = (area.h * display.k) as u32;
        let (step, back) = work
            .spawn(async move {
                let frame = shoot()?;
                let step = stitcher.push(frame.pix());
                let news = matches!(step, Step::Grew(_));
                let preview = news.then(|| stitcher.preview(strip as u32, high));
                Ok::<_, String>(((step, preview), stitcher))
            })
            .await?;
        stitcher = back;
        let (step, preview) = step;
        match step {
            Step::Grew(_) => (quiet, lost) = (0, 0),
            Step::Same => quiet += 1,
            Step::Back => {}
            Step::Lost => lost += 1,
        }
        if let Some(preview) = preview {
            let rows = stitcher.height() as f32 / display.k;
            let _ = cx.update(|cx| windows.show(rows, preview, cx));
        }
        // By hand nobody knows where the end is; the person says so.
        if auto && (quiet >= QUIET || lost >= QUIET) {
            break;
        }
    }
    Ok(work.spawn(async move { stitcher.finish() }).await)
}

impl Windows {
    fn show(&self, rows: f32, preview: Bitmap, cx: &mut App) {
        if let Some(w) = self.bar {
            let _ = w.update(cx, |b, _, cx| {
                b.rows = rows;
                cx.notify();
            });
        }
        if let Some(w) = self.strip {
            let _ = w.update(cx, |s, window, cx| {
                if let Some(old) = s.picture.replace(Arc::new(Picture::new(preview))) {
                    old.forget(window);
                }
                cx.notify();
            });
        }
    }
}

fn finish(pick: Pick, b: Bitmap, cx: &mut App) {
    let k = pick.display.k;
    let (id, path) = {
        let library = &app::model(cx).read(cx).library;
        match library.reserve() {
            Ok(id) => (id.clone(), library.picture(&id)),
            Err(err) => return app::failed("저장하지 못했습니다", &err, cx),
        }
    };
    let at = pick.r.shift(pick.display.r.x, pick.display.r.y);
    let place = rect(at.x, at.y, b.w as f32 / k, b.h as f32 / k);
    let item = Item::new(id.clone(), Kind::Image, "스크롤", place, k);
    let Some(picture) = app::add(item, Some(b), cx) else {
        return;
    };
    let pixels = picture.clone();
    let write = cx.background_executor().spawn(async move {
        let png = mccore::mac::picture::png(pixels.pix(), k)?;
        write_whole(&path, &png)
    });
    cx.spawn(async move |_| {
        if let Err(err) = write.await {
            app::log("picture not saved", err);
        }
    })
    .detach();
    app::refresh(&id, picture.clone(), cx);
    app::read_text(id.clone(), picture, cx);
    editor::open(&id, cx);
}

pub struct Bar {
    rows: f32,
    auto: bool,
}

impl Render for Bar {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let text = if self.auto || self.rows > 0. {
            format!("{}px", self.rows.round())
        } else {
            "영역 안을 스크롤하세요".into()
        };
        base(div()).size_full().child(
            pop().size_full().child(
                row().child(div().flex_1().px(px(10.)).child(text)).child(
                    button("stop", Tone::Ink)
                        .child("완료")
                        .on_click(|_, _, cx| cx.defer(stop)),
                ),
            ),
        )
    }
}

pub struct Strip {
    picture: Option<Arc<Picture>>,
}

impl Render for Strip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let picture = self.picture.clone();
        base(div()).size_full().child(
            pop().size_full().child(
                div()
                    .size_full()
                    .rounded(px(RADIUS))
                    .bg(c(WELL))
                    .overflow_hidden()
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |all, _, window, _| {
                                let Some(p) = picture else {
                                    return;
                                };
                                // The newest rows stay in view at the bottom.
                                let w = f32::from(all.size.width);
                                let h = w * p.h as f32 / p.w as f32;
                                let y = f32::from(all.origin.y)
                                    + (f32::from(all.size.height) - h).min(0.);
                                let to = rect(f32::from(all.origin.x), y, w, h);
                                p.paint(app::area(to), px(0.), window);
                            },
                        )
                        .size_full(),
                    ),
            ),
        )
    }
}
