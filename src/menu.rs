//! The menu under the menu bar icon.

use std::time::{Duration, Instant};

use gpui::{
    div, prelude::*, px, App, ClickEvent, Context, Div, Entity, FocusHandle, FontWeight, Global,
    SharedString, Stateful, Window,
};
use mccore::geom::{rect, Rect};
use mccore::keys::Act;
use mccore::library::Kind;
use mccore::time::{ago, now_ms};

use crate::app::{self, open_pop, Key, Model};
use crate::card::fit;
use crate::icons::{icon, Icon};
use crate::theme::*;
use crate::widgets::*;
use crate::{library, native, overlay, settings};

const WIDTH: f32 = 332.;
/// Room at the sides and below for the shadow.
const ROOM: f32 = 24.;
/// Between the icon and the menu.
const DROP: f32 = 6.;

const TILES: f32 = 84.;
const LINE_ROW: f32 = 36.;
const RULE: f32 = 13.;
const RECENT: f32 = 32.;
const CAPTURE: f32 = 56.;

pub struct Menu {
    model: Entity<Model>,
    focus: FocusHandle,
    /// How many captures there was room for when it opened.
    recent: usize,
}

/// When the menu lost the focus, and closed because of it.
struct Left(Instant);
impl Global for Left {}

/// Opens the menu under the menu bar icon at `at`, or closes it.
pub fn toggle(at: Rect, cx: &mut App) {
    if app::close(&Key::Menu, cx) {
        return;
    }
    // This very click on the icon may have taken the focus and closed it.
    let left = cx.try_global::<Left>();
    if left.is_some_and(|l| l.0.elapsed() < Duration::from_millis(300)) {
        return;
    }
    let model = app::model(cx);
    let recent = model.read(cx).library.items().len().min(3);
    let at = place(at, height(recent), app::display_at(at.center()).r);
    let opened = open_pop(at, true, cx, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        cx.observe(&model, |_, _, cx| cx.notify()).detach();
        cx.observe_window_activation(window, |_, window, cx| {
            if native::ns(window).is_none_or(|w| !w.isKeyWindow()) {
                cx.set_global(Left(Instant::now()));
                window.remove_window();
            }
        })
        .detach();
        Menu {
            model,
            focus,
            recent,
        }
    });
    if let Some(window) = opened {
        app::keep(Key::Menu, window.into(), cx);
    }
}

/// The menu's height: everything in it has a fixed one.
fn height(recent: usize) -> f32 {
    let captures = match recent {
        0 => 0.,
        n => RECENT + n as f32 * CAPTURE + RULE,
    };
    // The padding and the border of `pop`.
    14. + TILES + RULE + LINE_ROW + RULE + captures + 2. * LINE_ROW
}

/// The window for a menu of this height below `icon`, kept on the screen.
fn place(icon: Rect, height: f32, screen: Rect) -> Rect {
    let x = (icon.center().x - WIDTH / 2.)
        .min(screen.right() - WIDTH - 8.)
        .max(screen.x + 8.);
    rect(
        x.round() - ROOM,
        icon.bottom(),
        WIDTH + 2. * ROOM,
        DROP + height + ROOM,
    )
}

/// Does `f`, and closes the menu. The overlay closes it itself, to wait until
/// it is off the screen.
fn act(f: impl Fn(&mut App) + Clone + 'static) -> impl Fn(&ClickEvent, &mut Window, &mut App) {
    move |_, _, cx| {
        let f = f.clone();
        cx.defer(move |cx| {
            f(cx);
            app::close(&Key::Menu, cx);
        });
    }
}

/// Takes the last area again once the menu, which may cover it, is gone.
fn again(cx: &mut App) {
    app::close(&Key::Menu, cx);
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(40))
            .await;
        let _ = cx.update(app::again);
    })
    .detach();
}

fn rule() -> Div {
    div().h(px(1.)).mx(px(4.)).my(px(6.)).bg(ca(LINE))
}

fn line(id: &'static str, i: Icon, label: &'static str) -> Stateful<Div> {
    button(id, Tone::Plain)
        .h(px(LINE_ROW))
        .px(px(10.))
        .gap(px(10.))
        .font_weight(FontWeight::NORMAL)
        .child(icon(i, MUTED))
        .child(div().flex_1().child(label))
}

impl Menu {
    fn tiles(&self, cx: &App) -> Div {
        let keys = &app::settings(cx).keys;
        div().flex().gap(px(2.)).children(overlay::MODES.iter().map(
            |(mode, label, i, shortcut)| {
                let mode = *mode;
                div()
                    .id(*label)
                    .group("tile")
                    .flex_1()
                    .h(px(TILES))
                    .pt(px(12.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .rounded(px(RADIUS))
                    .hover(|s| s.bg(ca(HOVER)))
                    .child(
                        icon(*i, MUTED)
                            .size(px(18.))
                            .mb(px(8.))
                            .group_hover("tile", |s| s.text_color(c(FG))),
                    )
                    .child(*label)
                    .child(key(keys.get(*shortcut), FAINT).mt(px(2.)))
                    .on_click(act(move |cx| overlay::open(mode, cx)))
            },
        ))
    }

    fn capture(&self, at: usize, now: i64, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let m = self.model.read(cx);
        let item = m.library.items().get(at)?;
        let (id, kind, color) = (item.id.clone(), item.kind, item.color);
        let when = ago(item.at, now);
        // One line of a text that may be pages long.
        let title = item.title(m.settings.color);
        let title: String = title.chars().take(80).collect();
        let title = title.replace('\n', " ");
        let well = div()
            .w(px(64.))
            .h(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(c(if kind == Kind::Color { color } else { WELL }));
        let well = match kind {
            Kind::Color => well,
            Kind::Text => well.child(icon(Icon::Text, MUTED)),
            Kind::Image | Kind::Record => {
                let picture = self.model.update(cx, |m, cx| m.thumb(&id, cx));
                well.children(picture.map(fit))
            }
        };
        let on = |f: fn(&str, &mut App)| {
            let id = id.clone();
            act(move |cx| f(&id, cx))
        };
        Some(
            div()
                .id(SharedString::from(id.clone()))
                .h(px(CAPTURE))
                .px(px(6.))
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(px(RADIUS))
                .hover(|s| s.bg(ca(HOVER)))
                .on_click(on(app::edit))
                .child(well)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        // GPUI ends a text with … only in a box of a set width.
                        .child(div().w(px(186.)).truncate().child(title))
                        .child(
                            div()
                                .text_size(px(SMALL))
                                .line_height(px(18.))
                                .text_color(c(FAINT))
                                .child(when),
                        ),
                )
                .child(
                    icon_button("copy", Icon::Copy, Look::Plain)
                        .tooltip(tip("복사", ""))
                        .on_click(on(app::copy)),
                ),
        )
    }
}

impl Render for Menu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = now_ms();
        let captures: Vec<_> = (0..self.recent)
            .filter_map(|i| self.capture(i, now, cx))
            .collect();
        let again_key = app::settings(cx).keys.get(Act::Again);
        base(div())
            .size_full()
            .px(px(ROOM))
            .pt(px(DROP))
            .pb(px(ROOM))
            .track_focus(&self.focus)
            .on_key_down(|e, window, _| {
                if e.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .child(
                pop()
                    .size_full()
                    .on_mouse_down_out(|_, window, _| window.remove_window())
                    .child(self.tiles(cx))
                    .child(rule())
                    .child(
                        line("again", Icon::Again, "이전 영역 다시 캡처")
                            .child(key(again_key, FAINT))
                            .on_click(|_, _, cx| cx.defer(again)),
                    )
                    .child(rule())
                    .when(self.recent > 0, |d| {
                        d.child(
                            div()
                                .h(px(RECENT))
                                .pl(px(10.))
                                .pr(px(4.))
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(SMALL))
                                .text_color(c(FAINT))
                                .child("최근")
                                .child(
                                    button("library", Tone::Plain)
                                        .h(px(24.))
                                        .px(px(6.))
                                        .rounded(px(6.))
                                        .font_weight(FontWeight::NORMAL)
                                        .child("모두 보기")
                                        .on_click(act(library::open)),
                                ),
                        )
                        .children(captures)
                        .child(rule())
                    })
                    .child(line("settings", Icon::Tune, "설정").on_click(act(settings::open)))
                    .child(line("quit", Icon::Power, "종료").on_click(|_, _, cx| cx.quit())),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hangs_under_the_icon_and_stays_on_its_screen() {
        let screen = rect(-1920., 0., 1920., 1080.);
        let shown = |icon: Rect| place(icon, 400., screen).grow(-ROOM, 0.);
        let under = shown(rect(-1000., 4., 26., 22.));
        assert_eq!((under.center().x, under.y), (-987., 26.));
        assert_eq!(shown(rect(-30., 4., 26., 22.)).right(), -8.);
        assert_eq!(shown(rect(-1920., 4., 26., 22.)).x, -1912.);
    }
}
