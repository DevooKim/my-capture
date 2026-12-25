//! The menu bar icon and the shortcuts that work everywhere.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use mccore::doc::{round_rect, Op, Seg};
use mccore::geom::{pt, rect, Pt, Rect};
use mccore::keys::{Act, Keys, Scope, ENTRIES};
use mccore::mac::draw;
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::{app, native, theme};

/// What happened outside our windows.
#[derive(Clone, Copy, Debug)]
pub enum Event {
    Shortcut(Act),
    /// The menu bar icon was clicked; it is at this place, in the coordinates
    /// of `Display::r`.
    Icon(Rect),
}

pub type Events = async_channel::Sender<Event>;

pub struct Shell {
    tray: Option<TrayIcon>,
    manager: Option<GlobalHotKeyManager>,
    listening: Vec<HotKey>,
    /// Which shortcut an id from the system stands for.
    acts: Arc<Mutex<HashMap<u32, Act>>>,
}

impl Shell {
    pub fn new(events: Events, keys: &Keys, icon: bool) -> Shell {
        let acts: Arc<Mutex<HashMap<u32, Act>>> = Arc::default();
        let manager = GlobalHotKeyManager::new()
            .map_err(|e| app::log("shortcuts", e))
            .ok();
        let (seen, sender) = (acts.clone(), events.clone());
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            let act = seen.lock().ok().and_then(|a| a.get(&e.id).copied());
            if let (HotKeyState::Pressed, Some(act)) = (e.state, act) {
                let _ = sender.try_send(Event::Shortcut(act));
            }
        }));
        TrayIconEvent::set_event_handler(Some(move |e| {
            if let TrayIconEvent::Click {
                rect: r,
                button: MouseButton::Left | MouseButton::Right,
                button_state: MouseButtonState::Down,
                ..
            } = e
            {
                let _ = events.try_send(Event::Icon(place(r)));
            }
        }));
        let mut shell = Shell {
            tray: None,
            manager,
            listening: Vec::new(),
            acts,
        };
        shell.show(icon);
        shell.listen(keys);
        shell
    }

    /// Puts the icon into the menu bar, or takes it out.
    pub fn show(&mut self, icon: bool) {
        // Without an owner it is gone.
        self.tray = None;
        if icon {
            let tray = TrayIconBuilder::new()
                .with_icon_templated(mark(0))
                .with_tooltip("my-capture");
            self.tray = tray.build().map_err(|e| app::log("menu bar", e)).ok();
        }
    }

    /// Takes the shortcuts from `keys`, giving back the ones held before.
    pub fn listen(&mut self, keys: &Keys) {
        self.pause();
        let Some(manager) = &self.manager else {
            return;
        };
        for entry in ENTRIES.iter().filter(|e| e.scope == Scope::Anywhere) {
            let key = keys.get(entry.act);
            if key.is_empty() {
                continue;
            }
            // `alt-1` is `alt+1` there; the key itself may be a hyphen.
            let written = key.replace('-', "+").replace("++", "+-");
            match written.parse::<HotKey>().map(|k| (k, manager.register(k))) {
                Ok((hotkey, Ok(()))) => {
                    self.listening.push(hotkey);
                    if let Ok(mut acts) = self.acts.lock() {
                        acts.insert(hotkey.id(), entry.act);
                    }
                }
                Ok((_, Err(err))) => app::log(key, err),
                Err(err) => app::log(key, err),
            }
        }
    }

    /// Lets go of every shortcut, so the settings can read one being typed.
    pub fn pause(&mut self) {
        if let Some(manager) = &self.manager {
            for hotkey in self.listening.drain(..) {
                let _ = manager.unregister(hotkey);
            }
        }
        if let Ok(mut acts) = self.acts.lock() {
            acts.clear();
        }
    }

    /// The icon is red while something is being recorded.
    pub fn recording(&self, on: bool) {
        if let Some(tray) = &self.tray {
            let _ = if on {
                tray.set_icon(Some(mark(theme::REC)))
            } else {
                tray.set_icon_templated(Some(mark(0)))
            };
        }
    }
}

/// Where the icon that was clicked is. The crate reports pixels of the display
/// it thinks of, and every display has a menu bar with a copy of the icon: when
/// the pointer is not on what it reports, the copy under the pointer is meant.
fn place(r: tray_icon::Rect) -> Rect {
    let r = rect(
        r.position.x as f32,
        r.position.y as f32,
        r.size.width as f32,
        r.size.height as f32,
    );
    let at = native::pointer();
    let display = app::display_at(at);
    under(at, r.scale(1. / display.k), display.r)
}

fn under(at: Pt, icon: Rect, screen: Rect) -> Rect {
    if icon.contains(at) {
        icon
    } else {
        rect(at.x - icon.w / 2., screen.y, icon.w, icon.h)
    }
}

/// The app's mark, a window between crop marks, 22 by 18 points at 2x. It is
/// as large as the system's symbols next to it, with lines as thick.
fn mark(color: u32) -> Icon {
    let corner = |x: f32, y: f32, dx: f32, dy: f32| {
        [
            Seg::Move(pt(x, y + dy * 4.2)),
            Seg::Line(pt(x, y + dy * 2.8)),
            Seg::Quad(pt(x + dx * 2.8, y), pt(x, y)),
            Seg::Line(pt(x + dx * 5., y)),
        ]
    };
    let marks = [
        corner(2.25, 2.5, 1., 1.),
        corner(19.75, 2.5, -1., 1.),
        corner(19.75, 15.5, -1., -1.),
        corner(2.25, 15.5, 1., -1.),
    ];
    let window = round_rect(rect(7., 6.5, 8., 5.), 1.4);
    let ops = [marks.concat(), window].map(|line| Op::Stroke(line, 1.5, color));
    let mut b = draw::sketch(&ops, 44, 36, 2.).expect("a canvas of 44 * 36 pixels");
    for px in b.data.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    Icon::from_rgba(b.data, b.w, b.h).expect("44 * 36 pixels")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_on_the_second_display_stays_there() {
        let icon = rect(1193., 0., 38., 30.);
        let (first, second) = (rect(0., 0., 1920., 1080.), rect(50., 1080., 1440., 900.));
        assert_eq!(under(pt(1200., 12.), icon, first), icon);
        let copy = under(pt(1129., 1092.), icon, second);
        assert_eq!(copy, rect(1110., 1080., 38., 30.));
    }
}
