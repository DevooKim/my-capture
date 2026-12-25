//! 보관함: every capture, newest first, found by the text in it.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    div, prelude::*, px, uniform_list, App, ClickEvent, Context, Div, Entity, KeyDownEvent,
    MouseButton, ScrollStrategy, SharedString, Stateful, Task, UniformListScrollHandle, Window,
};
use mccore::library::Kind;
use mccore::time::{ago, now_ms};

use crate::app::{self, open_window, Key, Model};
use crate::card::fit;
use crate::icons::{icon, Icon};
use crate::input::{self, field, InputEvent, TextInput};
use crate::picture::Picture;
use crate::theme::*;
use crate::widgets::*;

const KINDS: [(Option<Kind>, &str); 5] = [
    (None, "전체"),
    (Some(Kind::Image), "이미지"),
    (Some(Kind::Text), "텍스트"),
    (Some(Kind::Record), "녹화"),
    (Some(Kind::Color), "색상"),
];

const PAD: f32 = 20.;
/// Between two cards of a row, and between rows.
const GAP: (f32, f32) = (16., 20.);
const NARROWEST: f32 = 196.;
const PICTURE: f32 = 132.;
/// The picture, the title and the time.
const HEIGHT: f32 = PICTURE + 8. + 20. + 18.;
/// How long 삭제 waits for its second click.
const SURE: Duration = Duration::from_millis(2500);

pub struct Shelf {
    model: Entity<Model>,
    input: Entity<TextInput>,
    kind: Option<Kind>,
    query: String,
    /// What is shown, as places in `Library::items`; found again when stale.
    hits: Vec<usize>,
    stale: bool,
    scroll: UniformListScrollHandle,
    /// The pictures this window has on the GPU.
    drawn: HashMap<String, Arc<Picture>>,
    /// The capture that the next click on 삭제 deletes.
    doomed: Option<String>,
    _spare: Option<Task<()>>,
}

pub fn open(cx: &mut App) {
    open_window(
        Key::Library,
        "보관함",
        (920., 600.),
        Some((620., 420.)),
        cx,
        Shelf::new,
    );
}

/// How many cards fit next to each other, and how wide they are.
fn columns(width: f32) -> (usize, f32) {
    let inner = width - 2. * PAD;
    let n = ((inner + GAP.0) / (NARROWEST + GAP.0)).floor().max(1.);
    (n as usize, (inner - GAP.0 * (n - 1.)) / n)
}

impl Shelf {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = app::model(cx);
        let input = cx.new(|cx| TextInput::new("이미지 속 텍스트 검색", cx));
        input.read(cx).focus(window);
        cx.subscribe_in(
            &input,
            window,
            |shelf, input, event, window, cx| match event {
                InputEvent::Changed => shelf.search(cx),
                InputEvent::Cancel if input.read(cx).text().is_empty() => window.remove_window(),
                InputEvent::Cancel => {
                    input.update(cx, |input, cx| input.set_text("", cx));
                    shelf.search(cx);
                }
                InputEvent::Submit => {}
            },
        )
        .detach();
        cx.observe(&model, |shelf, _, cx| {
            shelf.stale = true;
            cx.notify();
        })
        .detach();
        cx.on_release(|shelf, cx| shelf.model.update(cx, |m, _| m.keep_thumbs(0)))
            .detach();
        Shelf {
            model,
            input,
            kind: None,
            query: String::new(),
            hits: Vec::new(),
            stale: true,
            scroll: UniformListScrollHandle::new(),
            drawn: HashMap::new(),
            doomed: None,
            _spare: None,
        }
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        self.query = self.input.read(cx).text().trim().to_string();
        self.show_top(cx);
    }

    fn show_top(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn keys(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.platform && e.keystroke.key == "f" {
            self.input.read(cx).focus(window);
            window.dispatch_action(Box::new(input::SelectAll), cx);
        }
    }

    /// Deleting is final, so the first click only asks.
    fn delete(&mut self, id: &str, e: &ClickEvent, cx: &mut Context<Self>) {
        if self.doomed.as_deref() != Some(id) {
            self.doomed = Some(id.into());
            self._spare = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SURE).await;
                let _ = this.update(cx, |shelf, cx| {
                    shelf.doomed = None;
                    cx.notify();
                });
            }));
            cx.notify();
        } else if e.click_count() != 2 {
            // A double click is one click made by habit, not an answer.
            self.doomed = None;
            let id = id.to_string();
            cx.defer(move |cx| app::remove(&id, cx));
        }
    }

    /// Finds again what is shown, and frees the pictures nobody keeps any more.
    fn settle(&mut self, room: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.model.update(cx, |m, _| m.keep_thumbs(room));
        let m = self.model.read(cx);
        if std::mem::take(&mut self.stale) {
            self.hits = m.library.find(self.kind, &self.query);
        }
        self.drawn.retain(|id, picture| {
            let kept = m.has_thumb(id, picture);
            if !kept {
                picture.forget(window);
            }
            kept
        });
    }

    fn rows(
        &mut self,
        rows: Range<usize>,
        (across, width): (usize, f32),
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let now = now_ms();
        rows.map(|row| {
            let end = ((row + 1) * across).min(self.hits.len());
            div()
                .flex()
                .gap(px(GAP.0))
                .h(px(GAP.1 + HEIGHT))
                .pt(px(GAP.1))
                .children((row * across..end).map(|i| self.card(self.hits[i], width, now, cx)))
        })
        .collect()
    }

    fn card(&mut self, at: usize, width: f32, now: i64, cx: &mut Context<Self>) -> Stateful<Div> {
        let m = self.model.read(cx);
        let item = &m.library.items()[at];
        let (id, kind, color) = (item.id.clone(), item.kind, item.color);
        let title = item.title(m.settings.color);
        let when = ago(item.at, now);
        let length = item.cut.map(|c| format!("{:.1}초", c.b - c.a));

        let act = |f: fn(&str, &mut App)| {
            let id = id.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let id = id.clone();
                cx.defer(move |cx| f(&id, cx));
            }
        };
        let well = div()
            .relative()
            .h(px(PICTURE))
            .rounded(px(10.))
            .border_1()
            .border_color(ca(LINE))
            .group_hover("open", |s| s.border_color(ca(0xffffff47)));
        let (well, title) = match kind {
            Kind::Color => (well.bg(c(color)), title),
            Kind::Text => {
                // Five lines fit; the rest is not worth shaping.
                let start: String = title.chars().take(400).collect();
                let text = div().h(px(100.)).overflow_hidden().child(start);
                let text = text.text_size(px(SMALL)).text_color(c(MUTED));
                (well.p(px(10.)).bg(c(WELL)).child(text), "텍스트".into())
            }
            Kind::Image | Kind::Record => {
                let picture = self.model.update(cx, |m, cx| m.thumb(&id, cx));
                if let Some(p) = &picture {
                    if !self.drawn.contains_key(&id) {
                        self.drawn.insert(id.clone(), p.clone());
                    }
                }
                let well = well
                    .p(px(9.))
                    .bg(c(WELL))
                    .children(picture.map(fit))
                    .children(length.map(|length| {
                        div()
                            .absolute()
                            .right(px(5.))
                            .bottom(px(5.))
                            .px(px(6.))
                            .rounded(px(6.))
                            .bg(c(POP))
                            .text_size(px(SMALL))
                            .child(length)
                    }));
                (well, title)
            }
        };
        let doomed = self.doomed.as_deref() == Some(&id);
        let tools = div()
            .absolute()
            .top(px(6.))
            .right(px(6.))
            .flex()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(10.))
            .bg(c(POP))
            .invisible()
            .group_hover("card", |s| s.visible())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                icon_button_sized("copy", Icon::Copy, Look::Plain, 28.)
                    .tooltip(tip("복사", ""))
                    .on_click(act(app::copy)),
            )
            .when(kind == Kind::Image, |d| {
                d.child(
                    icon_button_sized("pin", Icon::Pin, Look::Plain, 28.)
                        .tooltip(tip("고정", ""))
                        .on_click(act(crate::pin::open)),
                )
            })
            .child({
                let drop = if doomed {
                    square("sure", Look::Disabled, 28.)
                        .w(px(48.))
                        .bg(c(BAD))
                        .text_color(c(INK_FG))
                        .child("삭제")
                } else {
                    icon_button_sized("drop", Icon::Trash, Look::Plain, 28.)
                        .tooltip(tip("삭제", ""))
                };
                let id = id.clone();
                drop.on_click(cx.listener(move |s, e, _, cx| s.delete(&id, e, cx)))
            });
        div()
            .id(SharedString::from(id.clone()))
            .group("card")
            .relative()
            .w(px(width))
            .h(px(HEIGHT))
            .child(
                div()
                    .id("open")
                    .group("open")
                    .on_click(act(app::edit))
                    .child(well)
                    .child(div().w(px(width)).mt(px(8.)).truncate().child(title))
                    .child(
                        div()
                            .text_size(px(SMALL))
                            .line_height(px(18.))
                            .text_color(c(FAINT))
                            .child(when),
                    ),
            )
            .child(tools)
    }
}

impl Render for Shelf {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = window.viewport_size();
        let grid = columns(f32::from(all.width));
        let tall = (f32::from(all.height) / (GAP.1 + HEIGHT)).ceil() as usize + 1;
        // One screenful more, so scrolling back a little reads nothing.
        self.settle(2 * tall * grid.0, window, cx);

        let view = cx.weak_entity();
        let kinds = KINDS.map(|(k, label)| (k, SharedString::from(label), ""));
        let kinds = segments("kind", kinds, self.kind, move |kind, _, cx| {
            let _ = view.update(cx, |shelf, cx| {
                shelf.kind = kind;
                shelf.show_top(cx);
            });
        });
        let input = self.input.clone();
        let search = field(&self.input, window, cx)
            .w(px(220.))
            .ml(px(8.))
            .cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                input.read(cx).focus(window);
                cx.stop_propagation();
            })
            .child(icon(Icon::Find, MUTED))
            .child(self.input.clone());
        let none = self.hits.is_empty().then(|| {
            if self.query.is_empty() {
                "캡처가 없습니다".to_string()
            } else {
                format!("‘{}’ 검색 결과가 없습니다", self.query)
            }
        });
        page()
            .size_full()
            .flex()
            .flex_col()
            .bg(c(BG))
            .on_key_down(cx.listener(Self::keys))
            .child(
                header(false)
                    .child(title("보관함"))
                    .child(div().flex_1().min_w(px(16.)))
                    .child(kinds)
                    .child(search),
            )
            .child(match none {
                Some(text) => div()
                    .pt(px(PAD + 72.))
                    .px(px(PAD))
                    .text_center()
                    .text_color(c(MUTED))
                    .child(text)
                    .into_any_element(),
                None => uniform_list(
                    "cards",
                    self.hits.len().div_ceil(grid.0),
                    cx.processor(move |shelf, rows, _, cx| shelf.rows(rows, grid, cx)),
                )
                .track_scroll(self.scroll.clone())
                .flex_1()
                .px(px(PAD))
                .pb(px(PAD))
                .into_any_element(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_fill_the_row() {
        for width in [620., 920., 1440., 3008.] {
            let (n, w) = columns(width);
            assert!(w >= NARROWEST, "{width}");
            assert!((w + GAP.0) * n as f32 - GAP.0 + 2. * PAD - width < 0.01);
            // One more would not fit.
            assert!((NARROWEST + GAP.0) * (n + 1) as f32 - GAP.0 + 2. * PAD > width);
        }
        assert_eq!(columns(920.).0, 4);
        assert_eq!(columns(100.).0, 1);
    }
}
