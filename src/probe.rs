//! Debug builds only: runs the app against a picture instead of the screen,
//! in windows placed off every display, driven by a script. Nothing here
//! touches the person's screen, pointer, clipboard or captures.
//!
//! `MC_PROBE=<script>` turns it on, `MC_PROBE_SCREEN=<png at 2x>` is the
//! screen, `MC_PROBE_OUT=<folder>` takes the snapshots, `MC_PROBE_ROLL=<path>`
//! with `0.png`, `1.png` … after it shows an area being scrolled. One step per
//! line. With `MC_PROBE_DISPLAY=<id>` instead of a picture the script runs on
//! that real display, for what only a real one can show.
//!
//!     take image|text|record|scroll|color      as the shortcut does
//!     on overlay|card|menu|editor|…            which window the next steps go to
//!     pointer x y                              on the screen, before any window
//!     move x y | click x y [shift] | double x y | right x y
//!     press x y | drag x y | release x y       one mouse press, step by step
//!     rpress x y | rdrag x y | rrelease x y    the same with the right button
//!     wheel x y dy [alt|cmd]
//!     pinch x y by                             on a trackpad, 0.1 larger by a tenth
//!     key alt-shift-1                          GPUI's names
//!     down space | still space | up space      a key down, repeating, let go
//!     hold shift | hold                        modifiers down, up
//!     type 글자                                through the input method's calls
//!     size w h                                 the window's new size
//!     wait ms
//!     until text                               waits for it in `state`, 20 s
//!     snap name                                the window as a PNG
//!     state                                    what the app thinks, to stderr
//!     where                                    the window's frame and focus
//!     do library|settings|start|again|menu     what a menu item does
//!     do copy|save|edit                        with the newest capture
//!     do stop                                  ends a recording or scrolling

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use gpui::{AnyWindowHandle, App, AsyncApp, Keystroke, Modifiers, Window};
use mccore::geom::{pt, rect, Pt, Rect};
use mccore::mac::picture;
use mccore::mac::screen::{Display, Shot};
use mccore::mac::windows;
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{sel, MainThreadMarker};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventType, CGImage, CGMouseButton, CGScrollEventUnit,
};
use objc2_foundation::{NSPoint, NSString};

use crate::{app, menu, native, overlay};

/// The real display a script is limited to.
pub fn only_display() -> Option<u32> {
    std::env::var("MC_PROBE_DISPLAY").ok()?.parse().ok()
}

pub fn wanted() -> bool {
    std::env::var_os("MC_PROBE").is_some()
}

pub struct Fake {
    pub display: Display,
    screen: Shot,
    /// Pictures of an area being scrolled, one per look at it.
    rolls: Vec<Shot>,
    looked: AtomicUsize,
}

pub fn fake() -> Option<&'static Fake> {
    static FAKE: OnceLock<Option<Fake>> = OnceLock::new();
    FAKE.get_or_init(|| {
        let env = |n: &str| std::env::var_os(n).map(PathBuf::from);
        env("MC_PROBE")?;
        let screen = picture::open(&env("MC_PROBE_SCREEN")?).ok()?;
        let r = rect(0., 0., screen.w as f32 / 2., screen.h as f32 / 2.);
        Some(Fake {
            display: Display { id: 0, r, k: 2. },
            screen: Shot::of(screen.pix()).ok()?,
            rolls: (0..)
                .map_while(|n| {
                    let name = format!("{}{n}.png", env("MC_PROBE_ROLL")?.display());
                    Shot::of(picture::open(name.as_ref()).ok()?.pix()).ok()
                })
                .collect(),
            looked: AtomicUsize::new(0),
        })
    })
    .as_ref()
}

impl Fake {
    pub fn allowed(&self) -> bool {
        std::env::var_os("MC_PROBE_DENIED").is_none()
    }

    pub fn shoot(&self, area: Option<Rect>) -> Result<Shot, String> {
        match area {
            None => Ok(self.screen.clone()),
            Some(_) if !self.rolls.is_empty() => {
                let n = self.looked.fetch_add(1, Ordering::Relaxed);
                Ok(self.rolls[n.min(self.rolls.len() - 1)].clone())
            }
            Some(r) => {
                let r = r.scale(2.);
                let b = self
                    .screen
                    .srgb(r.x as u32, r.y as u32, r.w as u32, r.h as u32)?;
                Shot::of(b.pix())
            }
        }
    }

    pub fn shoot_window(&self, id: u32) -> Result<Shot, String> {
        let w = self.windows().into_iter().find(|w| w.id == id);
        self.shoot(Some(w.ok_or("no such window")?.r))
    }

    /// `MC_PROBE_MOVIE` as the recording; without it a recording cannot start.
    pub fn record(&self, out: &std::path::Path) -> Result<(), String> {
        std::thread::sleep(Duration::from_millis(400));
        let movie = std::env::var_os("MC_PROBE_MOVIE").ok_or("no MC_PROBE_MOVIE")?;
        std::fs::copy(movie, out)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// The windows of the mockup's desktop.
    pub fn windows(&self) -> Vec<windows::Window> {
        let window = |id, r, z, layer, radius| windows::Window {
            id,
            pid: 1,
            app: if layer == 24 {
                "Window Server"
            } else {
                "probe"
            }
            .into(),
            r,
            z,
            layer,
            radius,
        };
        vec![
            window(4, rect(0., 0., self.display.r.w, 30.), 3, 24, 0.),
            window(3, rect(1046., 106., 308., 640.), 2, 0, 48.),
            window(2, rect(72., 62., 720., 706.), 1, 0, 12.),
            window(1, rect(776., 614., 352., 232.), 0, 0, 12.),
        ]
    }
}

/// Windows go far away from every display.
pub fn away(r: Rect) -> Rect {
    if fake().is_some() {
        r.shift(-6000., -4000.)
    } else {
        r
    }
}

/// Where the script says the pointer is; the person's own never moves.
static POINTER: Mutex<Pt> = Mutex::new(pt(0., 0.));

pub fn pointer() -> Option<Pt> {
    wanted().then(|| *POINTER.lock().unwrap_or_else(|e| e.into_inner()))
}

/// macOS neither draws nor keeps a window that no display shows. These answers
/// make AppKit and GPUI treat ours as visible.
fn stay_visible() {
    extern "C-unwind" fn visible(_: *mut AnyObject, _: Sel) -> usize {
        1 << 1
    }
    extern "C-unwind" fn screen(_: *mut AnyObject, _: Sel) -> *mut AnyObject {
        let mtm = MainThreadMarker::new().expect("AppKit asks on the main thread");
        let screens = objc2_app_kit::NSScreen::screens(mtm);
        objc2::rc::Retained::as_ptr(&screens.objectAtIndex(0)) as *mut AnyObject
    }
    extern "C-unwind" fn keep(_: *mut AnyObject, _: Sel, r: CGRect, _: *mut AnyObject) -> CGRect {
        r
    }
    for name in [c"GPUIWindow", c"GPUIPanel"] {
        let Some(class) = AnyClass::get(name) else {
            continue;
        };
        let class = class as *const AnyClass as *mut AnyClass;
        type Answer = extern "C-unwind" fn(*mut AnyObject, Sel) -> usize;
        type Object = extern "C-unwind" fn(*mut AnyObject, Sel) -> *mut AnyObject;
        type Keep = extern "C-unwind" fn(*mut AnyObject, Sel, CGRect, *mut AnyObject) -> CGRect;
        unsafe {
            objc2::ffi::class_addMethod(
                class,
                sel!(occlusionState),
                std::mem::transmute::<Answer, objc2::runtime::Imp>(visible),
                c"Q@:".as_ptr(),
            );
            objc2::ffi::class_addMethod(
                class,
                sel!(screen),
                std::mem::transmute::<Object, objc2::runtime::Imp>(screen),
                c"@@:".as_ptr(),
            );
            objc2::ffi::class_addMethod(
                class,
                sel!(constrainFrameRect:toScreen:),
                std::mem::transmute::<Keep, objc2::runtime::Imp>(keep),
                c"{CGRect={CGPoint=dd}{CGSize=dd}}@:{CGRect={CGPoint=dd}{CGSize=dd}}@".as_ptr(),
            );
        }
    }
}

/// A window's picture. ScreenCaptureKit refuses windows off every display; the
/// old call, hidden from the headers since macOS 15, still answers.
fn snapshot(number: u32) -> Option<Shot> {
    extern "C" {
        fn dlsym(
            from: *mut std::ffi::c_void,
            name: *const std::ffi::c_char,
        ) -> *mut std::ffi::c_void;
    }
    type Create = extern "C" fn(CGRect, u32, u32, u32) -> *mut CGImage;
    unsafe {
        let f = dlsym(-2isize as *mut _, c"CGWindowListCreateImage".as_ptr());
        if f.is_null() {
            return None;
        }
        let f: Create = std::mem::transmute(f);
        let none = CGRect::new(
            CGPoint::new(f64::INFINITY, f64::INFINITY),
            CGSize::new(0., 0.),
        );
        let image = f(none, 1 << 3, number, 1 | 1 << 3);
        std::ptr::NonNull::new(image).map(|p| Shot(CFRetained::from_raw(p)))
    }
}

fn target(name: &str, cx: &App) -> Option<AnyWindowHandle> {
    cx.windows().into_iter().rev().find(|w| match name {
        "overlay" => w.downcast::<overlay::Overlay>().is_some(),
        "card" => w.downcast::<crate::card::View>().is_some(),
        "menu" => w.downcast::<menu::Menu>().is_some(),
        "pin" => w.downcast::<crate::pin::Pin>().is_some(),
        "editor" => w.downcast::<crate::editor::Editor>().is_some(),
        "reel" => w.downcast::<crate::reel::Reel>().is_some(),
        "library" => w.downcast::<crate::library::Shelf>().is_some(),
        "settings" => w.downcast::<crate::settings::Prefs>().is_some(),
        "start" => w.downcast::<crate::start::Start>().is_some(),
        "bar" => w.downcast::<crate::recording::Bar>().is_some(),
        "scrolling" => w.downcast::<crate::scrolling::Bar>().is_some(),
        "strip" => w.downcast::<crate::scrolling::Strip>().is_some(),
        "count" => w.downcast::<crate::countdown::Countdown>().is_some(),
        "frame" => w.downcast::<crate::frame::Frame>().is_some(),
        _ => false,
    })
}

fn held(words: &[&str]) -> Modifiers {
    Modifiers {
        control: words.contains(&"ctrl"),
        alt: words.contains(&"alt"),
        shift: words.contains(&"shift"),
        platform: words.contains(&"cmd"),
        function: false,
    }
}

pub fn run(cx: &mut App) {
    if fake().is_some() {
        stay_visible();
    }
    let path = std::env::var_os("MC_PROBE").unwrap_or_default();
    let script: Vec<String> = std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let out = std::env::var_os("MC_PROBE_OUT").map_or_else(std::env::temp_dir, PathBuf::from);
    cx.spawn(async move |cx| {
        let mut on = "overlay".to_string();
        let mut modifiers = Modifiers::default();
        for line in &script {
            let words: Vec<&str> = line.split_whitespace().collect();
            let n = |i: usize| {
                words
                    .get(i)
                    .and_then(|w| w.parse::<f32>().ok())
                    .unwrap_or(0.)
            };
            match words[0] {
                "wait" => pause(cx, n(1) as u64).await,
                "until" => {
                    let want = line[5..].trim();
                    let mut now = String::new();
                    for _ in 0..1000 {
                        now = cx.update(|cx| app::describe(cx)).unwrap_or_default();
                        if now.contains(want) {
                            break;
                        }
                        pause(cx, 20).await;
                    }
                    if !now.contains(want) {
                        eprintln!("[probe] never {want} in {now}");
                    }
                }
                "on" => on = words[1].into(),
                "pointer" => {
                    *POINTER.lock().unwrap_or_else(|e| e.into_inner()) = pt(n(1), n(2));
                }
                "take" => {
                    let mode = match words[1] {
                        "text" => overlay::Mode::Text,
                        "record" => overlay::Mode::Record,
                        "scroll" => overlay::Mode::Scroll,
                        "color" => overlay::Mode::Color,
                        _ => overlay::Mode::Image,
                    };
                    let _ = cx.update(|cx| overlay::open(mode, cx));
                }
                "do" => {
                    let _ = cx.update(|cx| match words[1] {
                        "library" => crate::library::open(cx),
                        "settings" => crate::settings::open(cx),
                        "start" => crate::start::open(cx),
                        "again" => app::again(cx),
                        "stop" => {
                            crate::recording::stop(cx);
                            crate::scrolling::stop(cx);
                        }
                        "menu" => menu::toggle(rect(1250., 4., 26., 22.), cx),
                        what @ ("copy" | "save" | "edit") => {
                            let newest = app::model(cx).read(cx).library.items().first();
                            let id = newest.map(|i| i.id.clone()).unwrap_or_default();
                            match what {
                                "copy" => app::copy(&id, cx),
                                "save" => app::save(&id, cx),
                                _ => app::edit(&id, cx),
                            }
                        }
                        other => eprintln!("[probe] cannot do {other}"),
                    });
                }
                "where" => {
                    let text = with(&on, cx, |window, _| {
                        let w = native::ns(window)?;
                        let (f, key) = (w.frame(), w.isKeyWindow());
                        let app = objc2_app_kit::NSRunningApplication::currentApplication();
                        Some(format!(
                            "{on} at {},{} {}x{} level {} key {key} app active {}",
                            f.origin.x,
                            f.origin.y,
                            f.size.width,
                            f.size.height,
                            w.level(),
                            app.isActive()
                        ))
                    });
                    eprintln!("[probe] {}", text.flatten().unwrap_or("no window".into()));
                }
                "state" => {
                    let _ = cx.update(|cx| eprintln!("[probe] {}", app::describe(cx)));
                }
                "snap" => {
                    // Two frames: one for what just changed, one to show it.
                    // Off every display the last one only shows once another follows.
                    with(&on, cx, |window, _| window.refresh());
                    pause(cx, 120).await;
                    let done = with(&on, cx, |window, _| {
                        let number = native::ns(window)?.windowNumber();
                        let shot = snapshot(u32::try_from(number).ok()?)?;
                        let (w, h) = shot.size();
                        let b = shot.srgb(0, 0, w, h).ok()?;
                        let path = out.join(format!("{}.png", words[1]));
                        std::fs::write(&path, picture::png(b.pix(), 2.).ok()?).ok()
                    });
                    if done.flatten().is_none() {
                        eprintln!("[probe] no snapshot of {on} for {}", words[1]);
                    }
                }
                "size" => {
                    let to = gpui::size(gpui::px(n(1)), gpui::px(n(2)));
                    with(&on, cx, |window, _| window.resize(to));
                }
                "hold" => {
                    modifiers = held(&words[1..]);
                    send(&on, cx, &[Input::Held(modifiers)]);
                }
                "key" => {
                    let Ok(key) = Keystroke::parse(words[1]) else {
                        eprintln!("[probe] no key {}", words[1]);
                        continue;
                    };
                    let hit = with(&on, cx, |window, cx| {
                        window.dispatch_keystroke(key, cx);
                    });
                    // These two press a focused button when they are let go.
                    match words[1] {
                        "enter" => send(&on, cx, &[Input::Key(NSEventType::KeyUp, "\r", false)]),
                        "space" => send(&on, cx, &[Input::Key(NSEventType::KeyUp, " ", false)]),
                        _ => {}
                    }
                    if hit.is_none() {
                        eprintln!("[probe] no window {on} for {line}");
                    }
                }
                kind @ ("down" | "still" | "up") => {
                    let typed = if words[1] == "space" { " " } else { words[1] };
                    let way = if kind == "up" {
                        NSEventType::KeyUp
                    } else {
                        NSEventType::KeyDown
                    };
                    send(&on, cx, &[Input::Key(way, typed, kind == "still")]);
                }
                "type" => {
                    let text = line[5..].to_string();
                    let _ = cx.update(|cx| crate::input::type_text(&text, target(&on, cx), cx));
                }
                kind => {
                    let to = pt(n(1), n(2));
                    let extra = held(&words[3..]);
                    let inputs = mouse(kind, to, n(3), modifiers | extra);
                    if inputs.is_empty() {
                        eprintln!("[probe] no step {line}");
                    }
                    for input in inputs {
                        point_at(&on, to, cx);
                        send(&on, cx, &[input]);
                        pause(cx, 12).await;
                    }
                }
            }
            pause(cx, 30).await;
        }
        mccore::mac::system::drop_board();
        eprintln!("[probe] done");
        let _ = cx.update(|cx| cx.quit());
    })
    .detach();
}

async fn pause(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

/// The pointer on the screen for a place inside a window.
fn point_at(on: &str, p: Pt, cx: &mut AsyncApp) {
    let origin = with(on, cx, |window, _| {
        let height = mccore::mac::screen::displays()
            .first()
            .map_or(0., |d| d.r.h);
        native::ns(window).map(|w| {
            let f = w.frame();
            let far = away(Rect::default());
            pt(
                f.origin.x as f32 - far.x,
                height - (f.origin.y + f.size.height) as f32 - far.y,
            )
        })
    });
    if let Some(Some(o)) = origin {
        *POINTER.lock().unwrap_or_else(|e| e.into_inner()) = pt(o.x + p.x, o.y + p.y);
    }
}

/// What is handed to a window's view, the way AppKit does it.
enum Input<'a> {
    Mouse(NSEventType, Pt, isize, Modifiers),
    Wheel(Pt, f32, Modifiers),
    Pinch(f32),
    Held(Modifiers),
    /// A key down or up, by what it types, and whether it repeats.
    Key(NSEventType, &'a str, bool),
}

fn mouse(kind: &str, p: Pt, dy: f32, m: Modifiers) -> Vec<Input<'static>> {
    use NSEventType as T;
    let at = |t, clicks| Input::Mouse(t, p, clicks, m);
    let moved = || at(T::MouseMoved, 0);
    match kind {
        "move" => vec![moved()],
        "press" => vec![moved(), at(T::LeftMouseDown, 1)],
        "drag" => vec![at(T::LeftMouseDragged, 0)],
        "release" => vec![at(T::LeftMouseUp, 1)],
        "click" => vec![moved(), at(T::LeftMouseDown, 1), at(T::LeftMouseUp, 1)],
        "double" => vec![
            moved(),
            at(T::LeftMouseDown, 1),
            at(T::LeftMouseUp, 1),
            at(T::LeftMouseDown, 2),
            at(T::LeftMouseUp, 2),
        ],
        "right" => vec![moved(), at(T::RightMouseDown, 1), at(T::RightMouseUp, 1)],
        "rpress" => vec![moved(), at(T::RightMouseDown, 1)],
        "rdrag" => vec![at(T::RightMouseDragged, 0)],
        "rrelease" => vec![at(T::RightMouseUp, 1)],
        "wheel" => vec![Input::Wheel(p, dy, m)],
        "pinch" => vec![moved(), Input::Pinch(dy)],
        _ => Vec::new(),
    }
}

fn flags(m: Modifiers) -> NSEventModifierFlags {
    let mut f = NSEventModifierFlags::empty();
    f.set(NSEventModifierFlags::Control, m.control);
    f.set(NSEventModifierFlags::Option, m.alt);
    f.set(NSEventModifierFlags::Shift, m.shift);
    f.set(NSEventModifierFlags::Command, m.platform);
    f
}

/// Calls the view's own event methods. Not inside a GPUI update: the view
/// starts one itself.
fn send(on: &str, cx: &mut AsyncApp, inputs: &[Input]) {
    let Some(Some(view)) = with(on, cx, |window, _| native::view(window)) else {
        return eprintln!("[probe] no window {on}");
    };
    let height = view.bounds().size.height;
    let at = |p: &Pt| NSPoint::new(p.x as f64, height - p.y as f64);
    // An event without a window is placed on the primary display.
    let screen = mccore::mac::screen::displays()
        .first()
        .map_or(0., |d| d.r.h as f64);
    let global = |p: &Pt| CGPoint::new(at(p).x, screen - at(p).y);
    for input in inputs {
        let (event, call) = match input {
            Input::Pinch(by) => {
                pinch(&view, *by);
                continue;
            }
            // Only an event made this way knows that it is of the right button.
            Input::Mouse(
                kind @ (NSEventType::RightMouseDown
                | NSEventType::RightMouseDragged
                | NSEventType::RightMouseUp),
                p,
                ..,
            ) => (
                CGEvent::new_mouse_event(None, CGEventType(kind.0 as u32), global(p), CGMouseButton::Right)
                    .and_then(|e| NSEvent::eventWithCGEvent(&e)),
                match *kind {
                    NSEventType::RightMouseDown => sel!(rightMouseDown:),
                    NSEventType::RightMouseDragged => sel!(rightMouseDragged:),
                    _ => sel!(rightMouseUp:),
                },
            ),
            Input::Mouse(kind, p, clicks, m) => (
                NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                    *kind, at(p), flags(*m), 0., 0, None, 0, *clicks, 1.,
                ),
                match *kind {
                    NSEventType::MouseMoved => sel!(mouseMoved:),
                    NSEventType::LeftMouseDown => sel!(mouseDown:),
                    NSEventType::LeftMouseDragged => sel!(mouseDragged:),
                    _ => sel!(mouseUp:),
                },
            ),
            Input::Held(m) => (
                NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                    NSEventType::FlagsChanged, NSPoint::ZERO, flags(*m), 0., 0, None,
                    &NSString::new(), &NSString::new(), false, 56,
                ),
                sel!(flagsChanged:),
            ),
            Input::Key(way, typed, held) => (
                NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                    *way, NSPoint::ZERO, flags(Modifiers::default()), 0., 0, None,
                    &NSString::from_str(typed), &NSString::from_str(typed), *held, 0,
                ),
                if *way == NSEventType::KeyUp { sel!(keyUp:) } else { sel!(keyDown:) },
            ),
            Input::Wheel(p, dy, m) => {
                let wheel = CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 1, *dy as i32, 0, 0);
                CGEvent::set_location(wheel.as_deref(), global(p));
                CGEvent::set_flags(wheel.as_deref(), CGEventFlags(flags(*m).0 as u64));
                (wheel.and_then(|w| NSEvent::eventWithCGEvent(&w)), sel!(scrollWheel:))
            }
        };
        if let Some(event) = event {
            let _: () =
                unsafe { objc2::runtime::MessageReceiver::send_message(&*view, call, (&*event,)) };
        }
    }
}

/// Goes through the application, which is where the app listens. The numbers
/// of a zoom gesture are in no header.
fn pinch(view: &objc2_app_kit::NSView, by: f32) {
    let window = view.window().map_or(0, |w| w.windowNumber());
    let event = CGEvent::new(None);
    let e = event.as_deref();
    CGEvent::set_type(e, CGEventType(29));
    CGEvent::set_integer_value_field(e, CGEventField(51), window as i64);
    CGEvent::set_integer_value_field(e, CGEventField(110), 8);
    CGEvent::set_double_value_field(e, CGEventField(113), by as f64);
    let event = event.and_then(|e| NSEvent::eventWithCGEvent(&e));
    if let (Some(event), Some(mtm)) = (event, MainThreadMarker::new()) {
        objc2_app_kit::NSApplication::sharedApplication(mtm).sendEvent(&event);
    }
}

fn with<R>(on: &str, cx: &mut AsyncApp, f: impl FnOnce(&mut Window, &mut App) -> R) -> Option<R> {
    cx.update(|cx| {
        let window = target(on, cx)?;
        window.update(cx, |_, window, cx| f(window, cx)).ok()
    })
    .ok()
    .flatten()
}
