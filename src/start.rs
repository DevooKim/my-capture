//! The first window: what macOS has to allow before anything can be captured.

use std::time::Duration;

use gpui::{
    div, prelude::*, px, App, Context, Div, FocusHandle, FontWeight, SharedString, Task, Window,
};
use mccore::mac::{ax, screen, system};

use crate::app::{self, open_window, Key};
use crate::eyes;
use crate::icons::{icon, Icon};
use crate::theme::*;
use crate::widgets::*;

pub struct Start {
    /// Without a focus no key gets to the window.
    focus: FocusHandle,
    allowed: (bool, bool),
    _watch: Task<()>,
}

pub fn open(cx: &mut App) {
    let size = (520., 410.);
    open_window(Key::Start, "my-capture", size, None, cx, |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        Start {
            focus,
            allowed: allowed(),
            _watch: watch(cx, |s: &mut Start, now| s.allowed = now),
        }
    });
}

/// Screen recording and accessibility, as macOS says right now.
pub fn allowed() -> (bool, bool) {
    (eyes::allowed(), ax::trusted())
}

/// macOS does not tell when a permission changes, so an open window looks.
pub fn watch<V: 'static>(
    cx: &mut Context<V>,
    mut change: impl FnMut(&mut V, (bool, bool)) + 'static,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let mut before = allowed();
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let now = allowed();
            if now == before {
                continue;
            }
            before = now;
            let told = this.update(cx, |v, cx| {
                change(v, now);
                cx.notify();
            });
            if told.is_err() {
                return;
            }
        }
    })
}

/// A setting: its name, what it means, and the control at the right.
pub fn line(name: impl Into<SharedString>, note: impl Into<SharedString>, control: Div) -> Div {
    line_in(FAINT, name, note, control)
}

/// The same with the note in another color.
pub fn line_in(
    color: u32,
    name: impl Into<SharedString>,
    note: impl Into<SharedString>,
    control: Div,
) -> Div {
    let note: SharedString = note.into();
    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .min_h(px(56.))
        .py(px(8.))
        .border_t_1()
        .border_color(ca(LINE))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(name.into())
                .when(!note.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(SMALL))
                            .line_height(px(18.))
                            .text_color(c(color))
                            .child(note),
                    )
                }),
        )
        .child(control)
}

/// The two permissions as settings, for this window and for 설정.
pub fn permissions((screen, tree): (bool, bool)) -> [Div; 2] {
    let state = |on: bool, id: &'static str, ask: fn(), page: system::Privacy| {
        if on {
            return div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(c(MUTED))
                .child(icon(Icon::Check, MUTED))
                .child("허용됨");
        }
        div().child(
            reach(button(id, Tone::Fill))
                .child("허용")
                .on_click(move |_, _, _| {
                    // The dialog appears once; after that only the settings help.
                    ask();
                    system::open_privacy(page);
                }),
        )
    };
    [
        line(
            "화면 기록",
            "화면 캡처와 녹화에 꼭 필요합니다",
            state(
                screen,
                "ask-screen",
                || {
                    screen::ask();
                },
                system::Privacy::Screen,
            ),
        ),
        line(
            "손쉬운 사용",
            "문단, 표, 코드를 더 정확히 구분하고 자동으로 스크롤합니다 (선택 사항)",
            state(
                tree,
                "ask-tree",
                system::ask_accessibility,
                system::Privacy::Accessibility,
            ),
        ),
    ]
}

impl Render for Start {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let ready = self.allowed.0;
        page()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(c(BG))
            .child(header(true))
            .child(
                div()
                    .flex_1()
                    .px(px(28.))
                    .pt(px(24.))
                    .pb(px(24.))
                    .flex()
                    .flex_col()
                    .child(icon(Icon::App, FG).size(px(32.)))
                    .child(
                        div()
                            .mt(px(16.))
                            .mb(px(12.))
                            .text_size(px(20.))
                            .line_height(px(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("my-capture 권한"),
                    )
                    .children(permissions(self.allowed))
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            // macOS tells a running app nothing about a new
                            // screen recording permission.
                            .when(!ready, |d| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .text_size(px(SMALL))
                                        .text_color(c(FAINT))
                                        .child("허용한 뒤 앱을 다시 열어 주세요"),
                                )
                                .child(
                                    reach(button("reopen", Tone::Fill))
                                        .child("다시 열기")
                                        .on_click(|_, _, cx| cx.restart()),
                                )
                            })
                            .when(ready, |d| {
                                d.justify_end().child(
                                    reach(button("begin", Tone::Ink)).child("시작").on_click(
                                        |_, window, cx| {
                                            app::change(cx, |s| s.started = true);
                                            window.remove_window();
                                        },
                                    ),
                                )
                            }),
                    ),
            )
    }
}
