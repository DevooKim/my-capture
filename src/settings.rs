//! The settings window. Every change is saved and applied at once.

use std::path::Path;

use gpui::{
    div, point, prelude::*, px, App, Context, Div, Entity, FocusHandle, FontWeight, KeyDownEvent,
    KeyUpEvent, Keystroke, Modifiers, ModifiersChangedEvent, PathPromptOptions, ScrollHandle,
    SharedString, Stateful, Subscription, Task, Window,
};
use mccore::color::Format;
use mccore::keys::{show, Act, Scope, ENTRIES};
use mccore::mac::system;
use mccore::settings::{After, Movie, Picture, Settings, Side, Unit};
use mccore::time::{local, now_ms};

use crate::app::{self, open_window, Key};
use crate::icons::{icon, Icon};
use crate::input::{field, InputEvent, TextInput};
use crate::overlay::pressed;
use crate::recording;
use crate::start::{self, line};
use crate::theme::*;
use crate::widgets::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    General,
    Capture,
    Record,
    Save,
    Keys,
    Allowed,
}

const PAGES: [(Page, &str, Icon); 6] = [
    (Page::General, "일반", Icon::Tune),
    (Page::Capture, "캡처", Icon::Image),
    (Page::Record, "녹화", Icon::Record),
    (Page::Save, "저장", Icon::Save),
    (Page::Keys, "단축키", Icon::Key),
    (Page::Allowed, "권한", Icon::Lock),
];

pub struct Prefs {
    page: Page,
    focus: FocusHandle,
    scroll: ScrollHandle,
    name: Entity<TextInput>,
    allowed: (bool, bool),
    /// Why the app does not open at login although it was asked to.
    refused: Option<SharedString>,
    /// One per shortcut, and the last for 기본값으로 복원.
    chips: Vec<FocusHandle>,
    /// The shortcut waiting for its new key.
    listening: Option<Act>,
    held: Modifiers,
    /// The key just recorded: until it is let go, its repeats and its release
    /// must not act.
    taken: Option<Keystroke>,
    /// The shortcut that kept its key, and why.
    why: Option<(Act, SharedString)>,
    _watch: Task<()>,
    _keys: Subscription,
}

pub fn open(cx: &mut App) {
    open_window(Key::Settings, "설정", (760., 560.), None, cx, Prefs::new);
}

impl Prefs {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&app::model(cx), |_, _, cx| cx.notify()).detach();
        cx.observe_window_activation(window, |p, window, cx| {
            if window.is_window_active() {
                // It may have been changed in System Settings meanwhile.
                login(None, cx);
            } else {
                p.stop(cx);
            }
        })
        .detach();
        cx.on_release(|p, cx| {
            if p.listening.is_some() {
                resume(cx);
            }
        })
        .detach();

        let name = cx.new(|cx| {
            let mut input = TextInput::new(mccore::settings::NAME, cx);
            let text = app::settings(cx).name.clone();
            input.set_text(&text, cx);
            input
        });
        cx.subscribe_in(&name, window, |p, name, event, window, cx| match event {
            InputEvent::Changed => {
                let text = name.read(cx).text();
                app::change(cx, |s| s.name = text);
            }
            InputEvent::Submit => window.focus(&p.focus),
            InputEvent::Cancel => window.remove_window(),
        })
        .detach();

        let (this, id) = (cx.weak_entity(), window.window_handle());
        let keys = cx.intercept_keystrokes(move |e, window, cx| {
            if window.window_handle() == id {
                let _ = this.update(cx, |p, cx| p.typed(&e.keystroke, cx));
            }
        });
        let focus = cx.focus_handle();
        window.focus(&focus);
        login(None, cx);
        Prefs {
            page: Page::General,
            focus,
            scroll: ScrollHandle::new(),
            name,
            allowed: start::allowed(),
            refused: None,
            chips: (0..=ENTRIES.len())
                .map(|_| cx.focus_handle().tab_stop(true))
                .collect(),
            listening: None,
            held: Modifiers::default(),
            taken: None,
            why: None,
            _watch: start::watch(cx, |p: &mut Prefs, now| p.allowed = now),
            _keys: keys,
        }
    }

    fn turn(&mut self, page: Page, cx: &mut Context<Self>) {
        self.stop(cx);
        self.why = None;
        if self.page != page {
            self.page = page;
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        cx.notify();
    }

    fn listen(&mut self, act: Act, cx: &mut Context<Self>) {
        self.listening = Some(act);
        self.held = Modifiers::default();
        self.why = None;
        app::model(cx).update(cx, |m, _| {
            if let Some(shell) = &mut m.shell {
                shell.pause();
            }
        });
        cx.notify();
    }

    /// Leaves the shortcut as it is.
    fn stop(&mut self, cx: &mut Context<Self>) {
        if self.listening.take().is_some() {
            resume(cx);
            cx.notify();
        }
    }

    /// Sees every key before anything acts on it.
    fn typed(&mut self, k: &Keystroke, cx: &mut Context<Self>) {
        let Some(act) = self.listening else {
            if self.taken.as_ref() == Some(k) {
                cx.stop_propagation();
            }
            return;
        };
        cx.stop_propagation();
        self.taken = Some(k.clone());
        let key = match pressed(k).as_str() {
            "escape" => return self.stop(cx),
            "backspace" | "delete" => String::new(),
            key => key.to_string(),
        };
        let mut set = Ok(());
        app::change(cx, |s| set = s.keys.set(act, &key));
        self.why = set.err().map(|why| (act, why.into()));
        self.stop(cx);
    }

    fn key_up(&mut self, e: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.taken.take().is_some_and(|k| k.key == e.keystroke.key) {
            cx.stop_propagation();
        }
    }

    fn modifiers(&mut self, e: &ModifiersChangedEvent, _: &mut Window, cx: &mut Context<Self>) {
        // macOS sends no key-up for a key held with ⌘.
        if self.taken.as_ref().is_some_and(|k| k.modifiers.platform) {
            self.taken = None;
        }
        if self.listening.is_some() {
            self.held = e.modifiers;
            cx.notify();
        }
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match pressed(&e.keystroke).as_str() {
            "escape" => window.remove_window(),
            "tab" => window.focus_next(),
            "shift-tab" => window.focus_prev(),
            _ => return,
        }
        cx.stop_propagation();
        if let Some(i) = self.chips.iter().position(|h| h.is_focused(window)) {
            self.scroll.scroll_to_item(place(i));
        }
    }

    fn general(&self, s: &Settings, cx: &mut Context<Self>) -> Vec<Div> {
        let login = reach(switch("login", s.login))
            .p(px(1.))
            .on_click(cx.listener(|_, _, _, cx| login(Some(!app::settings(cx).login), cx)));
        let why = self.refused.clone().unwrap_or_default();
        vec![
            start::line_in(BAD, "로그인 시 자동 실행", why, div().child(login)),
            line(
                "메뉴 막대에 아이콘 표시",
                "숨겨도 단축키는 작동합니다. 앱을 다시 실행하면 이 창이 열립니다",
                flip("icon", s.icon, |s| s.icon = !s.icon),
            ),
            line(
                "미리보기 위치",
                "캡처한 뒤 화면 구석에 잠시 나타나는 작은 창입니다",
                choice(
                    "side",
                    [(Side::Left, "왼쪽 아래"), (Side::Right, "오른쪽 아래")],
                    s.side,
                    |s, v| s.side = v,
                ),
            ),
            line(
                "미리보기 표시 시간",
                "",
                choice(
                    "stay",
                    [(5, "5초"), (10, "10초"), (0, "닫을 때까지")],
                    s.stay,
                    |s, v| s.stay = v,
                ),
            ),
        ]
    }

    fn capture(s: &Settings) -> Vec<Div> {
        vec![
            line(
                "캡처 후 동작",
                "",
                choice(
                    "after",
                    [
                        (After::Copy, "클립보드에 복사"),
                        (After::Edit, "편집 창 열기"),
                    ],
                    s.after,
                    |s, v| s.after = v,
                ),
            ),
            line(
                "기본 선택 단위",
                "이미지 캡처에서 마우스를 올리면 먼저 선택되는 범위입니다",
                choice(
                    "unit",
                    [(Unit::Line, "한 줄"), (Unit::Paragraph, "문단")],
                    s.unit,
                    |s, v| s.unit = v,
                ),
            ),
            line(
                "창 캡처에 그림자 포함",
                "",
                flip("shadow", s.shadow, |s| s.shadow = !s.shadow),
            ),
            line(
                "색상 코드 형식",
                "",
                choice(
                    "color",
                    Format::ALL.map(|f| (f, f.label())),
                    s.color,
                    |s, v| s.color = v,
                ),
            ),
        ]
    }

    fn record(s: &Settings) -> Vec<Div> {
        let mic = reach(switch("mic", s.mic))
            .p(px(1.))
            .on_click(|_, _, cx| recording::toggle_mic(cx));
        vec![
            line(
                "저장 형식",
                "소리를 함께 녹음하면 MP4로 저장됩니다",
                choice(
                    "movie",
                    [(Movie::Gif, "GIF"), (Movie::Mp4, "MP4")],
                    s.movie,
                    |s, v| s.movie = v,
                ),
            ),
            line(
                "GIF 프레임 속도",
                "",
                choice(
                    "fps",
                    [(10, "10"), (15, "15"), (30, "30 fps")],
                    s.fps,
                    |s, v| s.fps = v,
                ),
            ),
            line(
                "시작 전 3초 카운트다운",
                "",
                flip("lead", s.lead, |s| s.lead = !s.lead),
            ),
            line(
                "시스템 소리 녹음",
                "",
                flip("sound", s.sound, |s| s.sound = !s.sound),
            ),
            line("마이크 녹음", "", div().child(mic)),
        ]
    }

    fn save(&self, s: &Settings, window: &Window, cx: &App) -> Vec<Div> {
        let folder = reach(button("folder", Tone::Fill))
            .child("변경")
            .on_click(|_, _, cx| choose_folder(cx));
        vec![
            line("저장 위치", short(&s.folder), div().child(folder)),
            line(
                "이미지 형식",
                "",
                choice(
                    "picture",
                    [(Picture::Png, "PNG"), (Picture::Jpeg, "JPEG")],
                    s.picture,
                    |s, v| s.picture = v,
                ),
            ),
            line(
                "이미지 크기",
                "Retina 화면의 원본은 화면에 보이는 크기의 2배입니다",
                choice(
                    "half",
                    [(false, "원본"), (true, "절반")],
                    s.half,
                    |s, v| s.half = v,
                ),
            ),
            line(
                "파일 이름",
                s.file_name(local(now_ms()), s.picture.ext()),
                field(&self.name, window, cx)
                    .w(px(240.))
                    .flex_none()
                    .child(self.name.clone()),
            ),
        ]
    }

    fn keys(&self, s: &Settings, cx: &mut Context<Self>) -> Vec<Div> {
        let mut rows = Vec::with_capacity(ENTRIES.len() + Scope::ALL.len() + 1);
        let mut scope = None;
        for (i, e) in ENTRIES.iter().enumerate() {
            let first = scope != Some(e.scope);
            if first {
                rows.push(
                    div()
                        .mt(px(if scope.is_none() { 8. } else { 20. }))
                        .mb(px(4.))
                        .text_size(px(SMALL))
                        .text_color(c(FAINT))
                        .child(e.scope.label()),
                );
                scope = Some(e.scope);
            }
            let why = match &self.why {
                Some((act, why)) if *act == e.act => why.clone(),
                _ => SharedString::default(),
            };
            let chip = self.chip(i, s.keys.get(e.act), cx);
            rows.push(
                start::line_in(BAD, e.label, why, div().child(chip))
                    .min_h(px(44.))
                    .py(px(4.)),
            );
        }
        let reset = reach(button("reset", Tone::Fill))
            .track_focus(&self.chips[ENTRIES.len()])
            .child("기본값으로 복원")
            .on_click(cx.listener(|p, _, _, cx| {
                p.why = None;
                app::change(cx, |s| s.keys.reset());
                cx.notify();
            }));
        rows.push(
            div()
                .mt(px(20.))
                .flex()
                .items_center()
                .gap(px(16.))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(SMALL))
                        .text_color(c(MUTED))
                        .child("단축키를 클릭한 뒤 새 키를 누르세요. ⌫ 삭제, Esc 취소"),
                )
                .child(reset),
        );
        rows
    }

    fn chip(&self, i: usize, key: &str, cx: &mut Context<Self>) -> Stateful<Div> {
        let act = ENTRIES[i].act;
        let on = self.listening == Some(act);
        let label: SharedString = if on && self.held.modified() {
            show(&pressed(&Keystroke {
                modifiers: self.held,
                ..Default::default()
            }))
            .into()
        } else if on {
            "키 입력…".into()
        } else if key.is_empty() {
            "없음".into()
        } else {
            show(key).into()
        };
        reach(button(
            ("chip", i),
            if on { Tone::Plain } else { Tone::Fill },
        ))
        .track_focus(&self.chips[i])
        .h(px(28.))
        .min_w(px(76.))
        .px(px(9.))
        .justify_center()
        .font_weight(FontWeight::NORMAL)
        .when(!on && key.is_empty(), |b| b.text_color(c(FAINT)))
        .when(on, |b| {
            b.border_2()
                .px(px(8.))
                .border_color(c(GUIDE))
                .text_color(c(MUTED))
                .on_mouse_down_out(cx.listener(|p, _, _, cx| p.stop(cx)))
        })
        .child(label)
        .on_click(cx.listener(move |p, _, _, cx| {
            if p.listening == Some(act) {
                p.stop(cx);
            } else {
                p.listen(act, cx);
            }
        }))
    }
}

/// Where the row of a shortcut, or the last row, is among the rows and the
/// names of the scopes above them.
fn place(chip: usize) -> usize {
    let scopes = ENTRIES.get(chip).map_or(Scope::ALL.len(), |e| {
        1 + Scope::ALL.iter().position(|s| *s == e.scope).unwrap_or(0)
    });
    chip + scopes
}

/// Gives the app its own shortcuts back.
fn resume(cx: &mut App) {
    app::model(cx).update(cx, |m, _| {
        if let Some(shell) = &mut m.shell {
            shell.listen(&m.settings.keys);
        }
    });
}

/// Asks macOS to open the app at login or not to, if told so, and takes over
/// what macOS says it will do.
fn login(want: Option<bool>, cx: &mut Context<Prefs>) {
    let work = cx.background_executor().spawn(async move {
        let asked = match want {
            // A test must not change what this Mac opens at login.
            #[cfg(debug_assertions)]
            Some(_) if crate::probe::fake().is_some() => Err("Operation not permitted".into()),
            Some(on) => system::open_at_login(on),
            None => Ok(()),
        };
        (asked, system::opens_at_login())
    });
    cx.spawn(async move |this, cx| {
        let (asked, on) = work.await;
        let _ = this.update(cx, |p, cx| {
            app::change(cx, |s| s.login = on);
            if want.is_some() || on {
                p.refused = match asked {
                    Err(err) => Some(format!("등록하지 못했습니다 · {err}").into()),
                    Ok(()) if want == Some(true) && !on => {
                        Some("시스템 설정 > 로그인 항목에서 허용해 주세요".into())
                    }
                    Ok(()) => None,
                };
                cx.notify();
            }
        });
    })
    .detach();
}

fn choose_folder(cx: &mut App) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("선택".into()),
    });
    cx.spawn(async move |cx| {
        let picked = picked.await;
        let _ = cx.update(|cx| match picked {
            Ok(Ok(Some(paths))) => {
                if let Some(folder) = paths.into_iter().next() {
                    app::change(cx, |s| s.folder = folder);
                }
            }
            Ok(Err(err)) => app::failed("폴더를 선택하지 못했습니다", &err.to_string(), cx),
            _ => {}
        });
    })
    .detach();
}

/// A folder the way people write it: `~/Pictures`.
fn short(folder: &Path) -> String {
    std::env::var_os("HOME")
        .and_then(|home| folder.strip_prefix(home).ok())
        .map_or_else(
            || folder.display().to_string(),
            |rest| format!("~/{}", rest.display()),
        )
}

/// A switch for one setting.
fn flip(id: &'static str, on: bool, set: fn(&mut Settings)) -> Div {
    div().child(
        reach(switch(id, on))
            .p(px(1.))
            .on_click(move |_, _, cx| app::change(cx, set)),
    )
}

/// One setting out of a few. With the keyboard it is a single stop, and the
/// arrows, Space and Enter go through it.
fn choice<T: Copy + PartialEq + 'static, const N: usize>(
    id: &'static str,
    items: [(T, &'static str); N],
    current: T,
    set: fn(&mut Settings, T),
) -> Div {
    let at = items.iter().position(|(v, _)| *v == current);
    let values = items.map(|(v, _)| v);
    let bar = segments(
        id,
        items.map(|(v, label)| (v, label.into(), "")),
        current,
        move |v, _, cx| app::change(cx, |s| set(s, v)),
    );
    div().child(
        reach(div().id(id))
            // The ring goes around the bar, which keeps its place in the row.
            .m(px(-1.))
            .rounded(px(RADIUS + 1.))
            .on_key_down(move |e, _, cx| {
                let next = match (pressed(&e.keystroke).as_str(), at) {
                    ("left" | "up", Some(i)) => (i + N - 1) % N,
                    ("right" | "down" | "space" | "enter", Some(i)) => (i + 1) % N,
                    ("left" | "up" | "right" | "down" | "space" | "enter", None) => 0,
                    _ => return,
                };
                cx.stop_propagation();
                app::change(cx, |s| set(s, values[next]));
            })
            .child(bar),
    )
}

impl Render for Prefs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = app::settings(cx).clone();
        let mut rows = match self.page {
            Page::General => self.general(&s, cx),
            Page::Capture => Self::capture(&s),
            Page::Record => Self::record(&s),
            Page::Save => self.save(&s, window, cx),
            Page::Keys => self.keys(&s, cx),
            Page::Allowed => start::permissions(self.allowed).into(),
        };
        if self.page != Page::Keys {
            rows[0].style().border_widths.top = Some(px(0.).into());
        }
        let page = self.page;
        crate::widgets::page()
            .size_full()
            .flex()
            .flex_col()
            .bg(c(BG))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .capture_key_up(cx.listener(Self::key_up))
            .on_modifiers_changed(cx.listener(Self::modifiers))
            // The keyboard starts over where the mouse was used.
            .capture_any_mouse_down(cx.listener(|p, _, window, _| window.focus(&p.focus)))
            .child(header(true).child(title("설정")))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .w(px(172.))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .px(px(8.))
                            .py(px(12.))
                            .border_r_1()
                            .border_color(ca(LINE))
                            .children(PAGES.map(|(to, label, i)| {
                                let on = to == page;
                                let color = if on { FG } else { MUTED };
                                reach(button(label, if on { Tone::Fill } else { Tone::Plain }))
                                    .when(on, |b| b.bg(ca(ON)))
                                    .px(px(9.))
                                    .gap(px(10.))
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(c(color))
                                    .child(icon(i, color))
                                    .child(label)
                                    .on_click(cx.listener(move |p, _, _, cx| p.turn(to, cx)))
                            })),
                    )
                    .child(
                        div()
                            .id("pane")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .px(px(24.))
                            .pt(px(8.))
                            .pb(px(24.))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .children(rows),
                    ),
            )
    }
}
