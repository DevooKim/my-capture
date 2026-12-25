//! A capture kept on the screen, above every window.

use std::sync::Arc;

use gpui::{
    canvas, div, prelude::*, px, App, Context, MouseButton, MouseDownEvent, MouseMoveEvent,
    ScrollDelta, ScrollWheelEvent, Window,
};
use mccore::geom::{pt, rect, Pt, Rect};

use crate::app::{self, open_pop};
use crate::icons::Icon;
use crate::picture::Picture;
use crate::theme::*;
use crate::widgets::*;
use crate::{frame, native};

/// Room around the picture for its shadow.
const ROOM: f32 = 24.;

pub struct Pin {
    id: String,
    picture: Arc<Picture>,
    radius: f32,
    /// Where the picture is, at which size, in the coordinates of `Display::r`.
    at: Rect,
    /// The size at 100%.
    full: (f32, f32),
    opacity: f32,
    grab: Option<Pt>,
    hover: bool,
}

/// Puts a capture where it was taken, with everything done to it.
pub fn open(id: &str, cx: &mut App) {
    let Some(item) = app::model(cx).read(cx).library.get(id).cloned() else {
        return;
    };
    let picture = app::picture(id, cx);
    let work = cx.background_executor().spawn(async move {
        let (b, k) = app::render(&item, picture.await?.pix(), None, false)?;
        Ok::<_, String>((Picture::new(b), k, item))
    });
    cx.spawn(async move |cx| {
        let made = work.await;
        let _ = cx.update(|cx| match made {
            Ok((picture, k, item)) => {
                let (w, h) = (picture.w as f32 / k, picture.h as f32 / k);
                let from = item.place.shift(item.doc.crop.x, item.doc.crop.y);
                let screen = app::display_at(from.center()).r;
                let fit = ((screen.w - 80.) / w).min((screen.h - 80.) / h).min(1.);
                let (w1, h1) = (w * fit, h * fit);
                let x = from.x.clamp(screen.x + 8., screen.right() - w1 - 8.);
                let y = from.y.clamp(
                    screen.y + 36.,
                    (screen.bottom() - h1 - 8.).max(screen.y + 36.),
                );
                let radius = if item.doc.backdrop.is_none() && item.doc.crop.w >= item.place.w {
                    item.radius
                } else {
                    0.
                };
                let pin = Pin {
                    id: item.id,
                    picture: Arc::new(picture),
                    radius,
                    at: rect(x, y, w1, h1),
                    full: (w, h),
                    opacity: 1.,
                    grab: None,
                    hover: false,
                };
                open_pop(pin.at.grow(ROOM, ROOM), false, cx, |_, _| pin);
            }
            Err(err) => app::failed("고정하지 못했습니다", &err, cx),
        });
    })
    .detach();
}

impl Pin {
    fn place(&self, window: &Window, cx: &App) {
        native::set_frame_next(window, self.at.grow(ROOM, ROOM), cx);
    }

    fn pressed(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.click_count == 2 {
            let id = self.id.clone();
            cx.defer(move |cx| app::edit(&id, cx));
            return;
        }
        let at = native::pointer();
        self.grab = Some(pt(at.x - self.at.x, at.y - self.at.y));
    }

    fn moved(&mut self, e: &MouseMoveEvent, window: &Window, cx: &App) {
        let Some(grab) = self.grab.filter(|_| e.dragging()) else {
            self.grab = None;
            return;
        };
        let at = native::pointer();
        self.at = rect(at.x - grab.x, at.y - grab.y, self.at.w, self.at.h);
        self.place(window, cx);
    }

    /// Scrolling sizes the picture around the pointer; with ⌥ it fades it.
    fn wheel(&mut self, e: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let dy = match e.delta {
            ScrollDelta::Pixels(d) => f32::from(d.y),
            ScrollDelta::Lines(d) => d.y * 20.,
        };
        if e.modifiers.alt {
            self.opacity = (self.opacity + dy / 500.).clamp(0.2, 1.);
            native::set_opacity(window, self.opacity);
            return;
        }
        let k = self.at.w / self.full.0;
        let to = (k * (dy / 400.).exp()).clamp(0.1, 3.);
        let p = native::pointer();
        let (dx, dy) = (p.x - self.at.x, p.y - self.at.y);
        self.at = rect(
            p.x - dx * to / k,
            p.y - dy * to / k,
            self.full.0 * to,
            self.full.1 * to,
        );
        self.place(window, cx);
    }
}

impl Render for Pin {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (picture, radius) = (self.picture.clone(), self.radius * self.at.w / self.full.0);
        let pin = cx.entity();
        base(div()).size_full().p(px(ROOM)).child(
            div()
                .id("pin")
                .group("pin")
                .relative()
                .size_full()
                .rounded(px(radius))
                .shadow_lg()
                .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
                .on_scroll_wheel(cx.listener(Self::wheel))
                .on_hover(cx.listener(|p, on: &bool, _, cx| {
                    p.hover = *on;
                    cx.notify();
                }))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |all, _, window, _| {
                            picture.paint(all, px(radius), window);
                            let r = rect(
                                all.origin.x.into(),
                                all.origin.y.into(),
                                all.size.width.into(),
                                all.size.height.into(),
                            );
                            frame::ring(r, radius, 0.5, 1., alpha(0xffffff, 0.3), window);
                            // On the window, so a quick drag does not leave it behind.
                            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                                if phase.bubble() {
                                    pin.update(cx, |p, cx| p.moved(e, window, cx));
                                }
                            });
                        },
                    )
                    .size_full(),
                )
                .when(self.hover, |d| {
                    d.child(
                        div().absolute().top(px(6.)).right(px(6.)).child(
                            icon_button_sized("unpin", Icon::Close, Look::Plain, 24.)
                                .bg(c(POP))
                                .tooltip(tip("고정 해제", ""))
                                .on_click(|_, window, _| window.remove_window()),
                        ),
                    )
                }),
        )
    }
}
