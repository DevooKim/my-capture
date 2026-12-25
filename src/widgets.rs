//! Buttons, switches and the other small parts every window is made of.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    div, font, prelude::*, px, AnyView, App, Context, Div, ElementId, Font, FontFeatures,
    FontWeight, MouseButton, SharedString, Stateful, Task, Window,
};
use mccore::keys::show;

use crate::icons::{icon, Icon};
use crate::native;
use crate::theme::*;

struct Tip {
    label: SharedString,
    key: SharedString,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .font_family(FONT)
            .text_size(px(SMALL))
            .line_height(px(16.))
            .flex()
            .gap(px(8.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(c(TIP))
            .border_1()
            .border_color(ca(BORDER))
            .text_color(c(FG))
            .child(self.label.clone())
            .when(!self.key.is_empty(), |d| {
                d.child(div().text_color(c(FAINT)).child(self.key.clone()))
            })
    }
}

/// What a button without words does, and its key as `Keys` stores it.
pub fn tip(label: &str, key: &str) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let (label, key) = (SharedString::from(label.to_string()), show(key).into());
    move |_, cx| {
        let (label, key) = (label.clone(), SharedString::clone(&key));
        cx.new(|_| Tip { label, key }).into()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Plain,
    /// A tool that can be switched on.
    On(bool),
    Disabled,
}

/// A 32px button with only an icon.
pub fn icon_button(id: impl Into<ElementId>, i: Icon, look: Look) -> Stateful<Div> {
    icon_button_sized(id, i, look, 32.)
}

pub fn icon_button_sized(
    id: impl Into<ElementId>,
    i: Icon,
    look: Look,
    size: f32,
) -> Stateful<Div> {
    let base = square(id, look, size);
    let color = match look {
        Look::On(true) => FG,
        Look::Disabled => 0x4a4a4a,
        _ => MUTED,
    };
    base.child(icon(i, color).when(look != Look::Disabled, |s| {
        s.group_hover("ib", |s| s.text_color(c(FG)))
    }))
}

/// The same button around something other than an icon.
pub fn square(id: impl Into<ElementId>, look: Look, size: f32) -> Stateful<Div> {
    div()
        .id(id)
        .group("ib")
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .when(look == Look::On(true), |d| d.bg(ca(ON)))
        .when(look != Look::On(true) && look != Look::Disabled, |d| {
            d.hover(|s| s.bg(ca(HOVER)))
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Ink,
    Fill,
    Plain,
}

/// A 32px button with words. Add icons and keys as children.
pub fn button(id: impl Into<ElementId>, tone: Tone) -> Stateful<Div> {
    let base = div()
        .id(id)
        .h(px(32.))
        .px(px(12.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .rounded(px(RADIUS))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    match tone {
        Tone::Ink => base
            .bg(c(INK))
            .text_color(c(INK_FG))
            .hover(|s| s.bg(c(0xffffff))),
        Tone::Fill => base.bg(ca(FILL)).hover(|s| s.bg(ca(ON))),
        Tone::Plain => base.hover(|s| s.bg(ca(HOVER))),
    }
}

/// Lets Tab reach a control, with a ring while it is there. A click does not
/// move the focus to it.
pub fn reach(control: Stateful<Div>) -> Stateful<Div> {
    control
        .tab_index(0)
        .border_1()
        .border_color(ca(0))
        .focus(|s| s.border_color(c(GUIDE)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// A key next to a label, as `Keys` stores it.
pub fn key(k: &str, color: u32) -> Div {
    div()
        .text_size(px(SMALL))
        .line_height(px(16.))
        .font_weight(FontWeight::NORMAL)
        .text_color(c(color))
        .child(show(k))
}

pub fn sep() -> Div {
    div()
        .w(px(1.))
        .h(px(20.))
        .flex_none()
        .mx(px(4.))
        .bg(ca(LINE))
}

pub fn row() -> Div {
    div().flex().items_center().gap(px(4.)).h(px(32.))
}

/// One choice out of a few. `keys` puts a key after a label.
pub fn segments<T: Copy + PartialEq + 'static>(
    id: &'static str,
    items: impl IntoIterator<Item = (T, SharedString, &'static str)>,
    current: T,
    pick: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    div()
        .flex()
        .flex_none()
        .p(px(2.))
        .rounded(px(RADIUS))
        .bg(ca(HOVER))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .children(items.into_iter().enumerate().map(|(i, (v, label, k))| {
            let (on, pick) = (v == current, pick.clone());
            div()
                .id((id, i))
                .h(px(28.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(6.))
                .whitespace_nowrap()
                .text_color(c(if on { FG } else { MUTED }))
                .when(on, |d| d.bg(ca(ON)))
                .hover(|s| s.text_color(c(FG)))
                .child(label)
                .when(!k.is_empty(), |d| d.child(key(k, FAINT)))
                .on_click(move |_, window, cx| pick(v, window, cx))
        }))
}

pub fn switch(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(36.))
        .h(px(22.))
        .flex_none()
        .p(px(2.))
        .flex()
        .when(on, |d| d.justify_end())
        .rounded_full()
        .bg(if on { c(GUIDE) } else { ca(0xffffff29) })
        .child(div().size(px(18.)).rounded_full().bg(c(FG)))
}

/// A checkbox with its label.
pub fn check(id: impl Into<ElementId>, on: bool, label: &'static str) -> Stateful<Div> {
    let mark = div()
        .size(px(16.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(5.));
    button(id, Tone::Plain)
        .font_weight(FontWeight::NORMAL)
        .text_color(c(if on { FG } else { MUTED }))
        .child(if on {
            mark.bg(c(INK))
                .child(icon(Icon::Check, INK_FG).size(px(12.)))
        } else {
            mark.border_1().border_color(c(FAINT))
        })
        .child(label)
}

/// A floating bar or menu.
pub fn pop() -> Div {
    div()
        .p(px(6.))
        .rounded(px(RADIUS_POP))
        .bg(c(POP))
        .border_1()
        .border_color(ca(BORDER))
        .shadow_lg()
}

/// The label next to the pointer. `quiet` for one that only informs.
pub fn label(text: SharedString, swatch: Option<u32>, quiet: bool) -> Div {
    let (back, ink) = if quiet {
        (POP, MUTED)
    } else {
        (GUIDE, GUIDE_FG)
    };
    div()
        .h(px(24.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(6.))
        .text_size(px(SMALL))
        .whitespace_nowrap()
        .bg(c(back))
        .text_color(c(ink))
        .when_some(swatch, |d, color| {
            d.child(
                div()
                    .size(px(12.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(ca(0xffffff59))
                    .bg(c(color)),
            )
        })
        .child(text)
}

/// The top of a window: 52px to move it by, room for the traffic lights.
pub fn header(small: bool) -> Stateful<Div> {
    div()
        .id("header")
        .h(px(52.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(2.))
        .pl(px(84.))
        .pr(px(10.))
        .bg(c(POP))
        .border_b_1()
        .border_color(ca(LINE))
        .on_mouse_down(MouseButton::Left, move |e, window, _| {
            if e.click_count == 2 && !small {
                window.titlebar_double_click();
            } else {
                native::drag(window);
            }
        })
}

/// The name in a header.
pub fn title(text: &'static str) -> Div {
    div().font_weight(FontWeight::MEDIUM).child(text)
}

/// The system face with digits of one width, for numbers that change.
pub fn numbers() -> Font {
    Font {
        features: FontFeatures(Arc::new(vec![("tnum".into(), 1)])),
        ..font(FONT)
    }
}

/// Text in every window: system face, 14px.
pub fn base(d: Div) -> Div {
    d.font_family(FONT)
        .text_size(px(BODY))
        .line_height(px(20.))
        .text_color(c(FG))
}

/// The root of a window with a title bar. ⌘W closes it.
pub fn page() -> Div {
    base(div()).on_action(|_: &crate::CloseWindow, window, _| window.remove_window())
}

/// A short message at the bottom of a window. It goes away by itself.
#[derive(Default)]
pub struct Toast {
    text: Option<(SharedString, bool)>,
    /// A color to show next to the text.
    swatch: Option<u32>,
    _gone: Option<Task<()>>,
}

impl Toast {
    /// `get` finds the toast in the view, to take it away again later.
    pub fn say<V: 'static>(
        view: &mut V,
        get: fn(&mut V) -> &mut Toast,
        text: impl Into<SharedString>,
        ok: bool,
        swatch: Option<u32>,
        cx: &mut Context<V>,
    ) {
        let gone = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1800))
                .await;
            let _ = this.update(cx, |v, cx| {
                get(v).text = None;
                cx.notify();
            });
        });
        *get(view) = Toast {
            text: Some((text.into(), ok)),
            swatch,
            _gone: Some(gone),
        };
        cx.notify();
    }

    /// Goes over the window's content, `bottom` points from its lower edge.
    pub fn view(&self, bottom: f32) -> Option<Div> {
        let (text, ok) = self.text.clone()?;
        let mark = match self.swatch {
            Some(color) => div()
                .size(px(14.))
                .rounded(px(4.))
                .border_1()
                .border_color(ca(0xffffff40))
                .bg(c(color))
                .into_any_element(),
            None if ok => icon(Icon::Check, FG).into_any_element(),
            None => icon(Icon::Alert, BAD).into_any_element(),
        };
        Some(
            div()
                .absolute()
                .bottom(px(bottom))
                .w_full()
                .flex()
                .justify_center()
                .child(
                    div()
                        .h(px(36.))
                        .px(px(14.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(10.))
                        .bg(c(TIP))
                        .border_1()
                        .border_color(ca(BORDER))
                        .shadow_lg()
                        .whitespace_nowrap()
                        .child(mark)
                        .child(text),
                ),
        )
    }
}
