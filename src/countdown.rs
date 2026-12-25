//! Counts down over the picked area before a delayed capture or a recording.
//! A click on the number cancels.

use std::time::Duration;

use gpui::{div, prelude::*, px, App, Context, FontWeight, Window};
use mccore::geom::rect;

use crate::app::{open_pop, Pick};
use crate::theme::*;
use crate::widgets::base;

pub struct Countdown {
    left: u32,
}

const SIDE: f32 = 96.;

pub fn start(pick: Pick, secs: u32, cx: &mut App, then: impl FnOnce(Pick, &mut App) + 'static) {
    let mid = pick.r.shift(pick.display.r.x, pick.display.r.y).center();
    let at = rect(mid.x - SIDE / 2., mid.y - SIDE / 2., SIDE, SIDE);
    let Some(window) = open_pop(at, false, cx, move |_, _| Countdown { left: secs }) else {
        return then(pick, cx);
    };
    cx.spawn(async move |cx| {
        for left in (0..secs).rev() {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let shown = window.update(cx, |c, window, cx| {
                c.left = left;
                cx.notify();
                if left == 0 {
                    window.remove_window();
                }
            });
            // Clicked away: the window is gone, and nothing is to happen.
            if shown.is_err() {
                return;
            }
        }
        // Long enough for the number to be off the screen.
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
        let _ = cx.update(|cx| then(pick, cx));
    })
    .detach();
}

impl Render for Countdown {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        base(div())
            .id("count")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .rounded(px(20.))
            .bg(c(POP))
            .border_1()
            .border_color(ca(BORDER))
            .child(
                div()
                    .text_size(px(40.))
                    .line_height(px(44.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.left.max(1).to_string()),
            )
            .child(
                div()
                    .text_size(px(SMALL))
                    .line_height(px(16.))
                    .text_color(c(FAINT))
                    .child("취소"),
            )
            .on_click(|_, window, _| window.remove_window())
    }
}
