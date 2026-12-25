//! my-capture: captures, records and annotates the screen from the menu bar.

mod app;
mod card;
mod countdown;
mod editor;
mod eyes;
mod frame;
mod icons;
mod input;
mod library;
mod loupe;
mod menu;
mod native;
mod overlay;
mod pages;
mod paint;
mod picture;
mod pin;
#[cfg(debug_assertions)]
mod probe;
mod recording;
mod reel;
mod scrolling;
mod settings;
mod shell;
mod start;
mod theme;
mod widgets;

use std::path::PathBuf;

use gpui::{actions, App, Application, KeyBinding};
use mccore::keys::Act;

use crate::app::Key;
use crate::overlay::Mode;
use crate::shell::{Event, Shell};

actions!(my_capture, [Quit, CloseWindow]);

#[global_allocator]
static PAGES: pages::Pages = pages::Pages;

/// `MC_DIR`, else ~/Library/Application Support/my-capture.
fn data_dir() -> PathBuf {
    std::env::var_os("MC_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default();
            home.join("Library/Application Support/my-capture")
        })
}

fn main() {
    let dir = data_dir();
    if let Err(err) = std::fs::create_dir_all(&dir) {
        eprintln!("[capture] cannot create {}: {err}", dir.display());
        std::process::exit(1);
    }
    let application = Application::new().with_assets(icons::Assets);
    // Opening the app again is the way back when its icon is hidden.
    application.on_reopen(|cx| {
        if unready(cx) {
            start::open(cx);
        } else {
            settings::open(cx);
        }
    });
    application.run(move |cx: &mut App| {
        input::bind_keys(cx);
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-w", CloseWindow, None),
        ]);
        // Quitting would lose the recording, so that ends first.
        cx.on_action(|_: &Quit, cx| {
            if recording::busy(cx) {
                recording::stop(cx);
            } else {
                cx.quit();
            }
        });
        native::dock(false);
        native::mend_key_windows();
        native::cursor_in_background();
        native::hear_all_drags();
        let pinched = cx.to_async();
        native::on_pinch(move |window, by| {
            let _ = pinched.update(|cx| editor::pinch(window, by, cx));
        });
        let model = app::init(dir, cx);
        cx.on_window_closed(|cx| {
            native::dock(app::has_window(cx));
            native::tidy(cx);
        })
        .detach();
        app::warm_up(cx);

        #[cfg(debug_assertions)]
        if probe::wanted() {
            return probe::run(cx);
        }

        let (tx, rx) = async_channel::unbounded();
        let s = app::settings(cx);
        let shell = Shell::new(tx, &s.keys, s.icon);
        model.update(cx, |m, _| m.shell = Some(shell));
        if unready(cx) {
            start::open(cx);
        }
        cx.spawn(async move |cx| {
            while let Ok(event) = rx.recv().await {
                let _ = cx.update(|cx| match event {
                    Event::Shortcut(act) => shortcut(act, cx),
                    Event::Icon(_) if recording::busy(cx) => recording::stop(cx),
                    Event::Icon(at) => menu::toggle(at, cx),
                });
            }
        })
        .detach();
    });
}

/// Nothing can be captured yet, or nobody was told how.
fn unready(cx: &App) -> bool {
    !app::settings(cx).started || !eyes::allowed()
}

fn shortcut(act: Act, cx: &mut App) {
    if recording::busy(cx) {
        if act == Act::Record {
            recording::stop(cx);
        }
        return;
    }
    if scrolling::busy(cx) {
        if act == Act::Scroll {
            scrolling::stop(cx);
        }
        return;
    }
    match act {
        Act::Image => overlay::open(Mode::Image, cx),
        Act::Text => overlay::open(Mode::Text, cx),
        Act::Record => overlay::open(Mode::Record, cx),
        Act::Scroll => overlay::open(Mode::Scroll, cx),
        Act::Color => overlay::open(Mode::Color, cx),
        Act::Again => app::again(cx),
        Act::Library if !app::close(&Key::Library, cx) => library::open(cx),
        _ => {}
    }
}
