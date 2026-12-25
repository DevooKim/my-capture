//! The small card in a corner that says a capture is done.

use std::time::Duration;

use gpui::{canvas, div, prelude::*, px, App, Context, Entity, Task, Window};
use mccore::geom::rect;
use mccore::library::{Item, Kind};
use mccore::settings::Side;

use crate::app::{self, open_pop, Key, Model};
use crate::icons::{icon, Icon};
use crate::theme::*;
use crate::widgets::*;

pub struct Card {
    /// The capture, unless there is none.
    id: Option<String>,
    message: String,
    mark: Mark,
}

#[derive(Clone, Copy, PartialEq)]
enum Mark {
    Done,
    Failed,
    /// Stays until another card takes its place.
    Busy,
}

impl Card {
    pub fn done(id: &str, message: &str) -> Card {
        Card {
            id: Some(id.into()),
            message: message.into(),
            mark: Mark::Done,
        }
    }

    pub fn busy(message: &str) -> Card {
        Card {
            id: None,
            message: message.into(),
            mark: Mark::Busy,
        }
    }

    pub fn failed(message: &str) -> Card {
        Card {
            id: None,
            message: message.into(),
            mark: Mark::Failed,
        }
    }
}

pub struct View {
    card: Card,
    model: Entity<Model>,
    leave: Option<Task<()>>,
}

const WIDTH: f32 = 256.;
/// Room around the card for its shadow.
const ROOM: f32 = 24.;
const PREVIEW: f32 = 168.;

/// Shows a card in place of the one there is.
pub fn show(card: Card, cx: &mut App) {
    let model = app::model(cx);
    let item = card
        .id
        .as_ref()
        .and_then(|id| model.read(cx).library.get(id).cloned());
    let preview = item.as_ref().map_or(0., |i| preview_height(i) + 6.);
    let (w, h) = (WIDTH + 2. * ROOM, preview + 46. + 2. * ROOM);
    let screen = app::here().r;
    let x = match app::settings(cx).side {
        Side::Left => screen.x + 16. - ROOM,
        Side::Right => screen.right() - 16. + ROOM - w,
    };
    let at = rect(x, screen.bottom() - 16. + ROOM - h, w, h);
    let opened = open_pop(at, false, cx, move |window, cx| {
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        let mut view = View {
            card,
            model,
            leave: None,
        };
        view.leave(window, cx);
        view
    });
    if let Some(window) = opened {
        app::keep(Key::Card, window.into(), cx);
    }
}

fn preview_height(item: &Item) -> f32 {
    match item.kind {
        Kind::Color => 72.,
        Kind::Text => 106.,
        _ => {
            let (w, h) = item.doc.size();
            let fit = ((WIDTH - 12.) / w).min(PREVIEW / h).min(1.);
            (h * fit).max(72.)
        }
    }
}

impl View {
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let secs = app::settings(cx).stay;
        if self.card.mark == Mark::Busy || (secs == 0 && self.card.mark == Mark::Done) {
            return;
        }
        // A failure does not wait for a click.
        let wait = Duration::from_secs(if secs == 0 { 5 } else { secs } as u64);
        self.leave = Some(cx.spawn_in(window, async move |_, cx| {
            cx.background_executor().timer(wait).await;
            let _ = cx.update(|window, _| window.remove_window());
        }));
    }

    fn preview(&self, item: &Item, cx: &mut Context<Self>) -> impl IntoElement {
        let height = preview_height(item);
        let well = div()
            .w_full()
            .h(px(height))
            .mb(px(6.))
            .rounded(px(RADIUS))
            .overflow_hidden()
            .bg(c(WELL));
        match item.kind {
            Kind::Color => well.bg(c(item.color)),
            Kind::Text => well
                .px(px(12.))
                .py(px(10.))
                .text_size(px(SMALL))
                .text_color(c(MUTED))
                .child(item.title(app::settings(cx).color)),
            _ => {
                let id = item.id.clone();
                let thumb = self.model.update(cx, |m, cx| m.thumb(&id, cx));
                well.when_some(thumb, |d, p| d.child(fit(p)))
            }
        }
    }
}

/// A picture in the middle of its box, as large as fits, never enlarged.
/// Thumbnails have two pixels per point.
pub fn fit(p: std::sync::Arc<crate::picture::Picture>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |all, _, window, _| {
            let (w, h) = (f32::from(all.size.width), f32::from(all.size.height));
            let (pw, ph) = (p.w as f32 / 2., p.h as f32 / 2.);
            let k = (w / pw).min(h / ph).min(1.);
            let at = rect(
                f32::from(all.origin.x) + (w - pw * k) / 2.,
                f32::from(all.origin.y) + (h - ph * k) / 2.,
                pw * k,
                ph * k,
            );
            p.paint(app::area(at), px(6.), window);
        },
    )
    .size_full()
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let item = self
            .card
            .id
            .as_ref()
            .and_then(|id| self.model.read(cx).library.get(id).cloned());
        let can_pin = item.as_ref().is_some_and(|i| i.kind == Kind::Image);
        let can_edit = item.as_ref().is_some_and(|i| i.kind != Kind::Color);
        let act = |f: fn(&str, &mut App)| {
            let id = self.card.id.clone().unwrap_or_default();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                let id = id.clone();
                cx.defer(move |cx| f(&id, cx));
            }
        };
        let color = item
            .as_ref()
            .filter(|i| i.kind == Kind::Color)
            .map(|i| i.title(app::settings(cx).color));
        base(div()).size_full().p(px(ROOM)).child(
            pop()
                .id("card")
                .size_full()
                .occlude()
                .on_hover(cx.listener(|v, on: &bool, window, cx| {
                    if *on {
                        v.leave = None;
                    } else {
                        v.leave(window, cx);
                    }
                }))
                .when_some(item, |d, item| d.child(self.preview(&item, cx)))
                .child(
                    row()
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(8.))
                                .pl(px(6.))
                                .child(match self.card.mark {
                                    Mark::Done => icon(Icon::Check, FG),
                                    Mark::Failed => icon(Icon::Alert, BAD),
                                    Mark::Busy => icon(Icon::Timer, MUTED),
                                })
                                .children(color)
                                .child(self.card.message.clone()),
                        )
                        .when(can_pin, |d| {
                            d.child(
                                icon_button("pin", Icon::Pin, Look::Plain)
                                    .tooltip(tip("고정", ""))
                                    .on_click(act(|id, cx| {
                                        app::close(&Key::Card, cx);
                                        crate::pin::open(id, cx);
                                    })),
                            )
                        })
                        .when(can_edit, |d| {
                            d.child(
                                icon_button("edit", Icon::Edit, Look::Plain)
                                    .tooltip(tip("편집", ""))
                                    .on_click(act(app::edit)),
                            )
                        })
                        .child(
                            icon_button("close", Icon::Close, Look::Plain)
                                .tooltip(tip("닫기", ""))
                                .on_click(|_, window, _| window.remove_window()),
                        ),
                ),
        )
    }
}
