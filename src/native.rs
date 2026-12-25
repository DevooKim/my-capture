//! What GPUI 0.2.2 does not do with a window on macOS.

use std::ptr::NonNull;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use block2::RcBlock;
use gpui::{App, ScrollDelta, ScrollWheelEvent, Window};
use mccore::blocks::Wheel;
use mccore::geom::{pt, Pt, Rect};
use mccore::mac::screen::displays;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{msg_send, sel, MainThreadMarker};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSEvent, NSEventMask, NSEventModifierFlags,
    NSEventType, NSTextInputContext, NSView, NSWindow, NSWindowAnimationBehavior,
    NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{kCGColorSpaceSRGB, CGColorSpace};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Above the menu bar, the Dock and full-screen apps.
pub const OVERLAY: isize = 1000;

pub fn view(window: &Window) -> Option<Retained<NSView>> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) }
}

pub fn ns(window: &Window) -> Option<Retained<NSWindow>> {
    view(window)?.window()
}

/// Between our coordinates (primary display's top left, y down) and AppKit's
/// (its bottom left, y up).
fn flip(r: Rect) -> CGRect {
    #[cfg(debug_assertions)]
    let r = crate::probe::away(r);
    let height = displays().first().map_or(0., |d| d.r.h);
    CGRect::new(
        CGPoint::new(r.x as f64, (height - r.y - r.h) as f64),
        CGSize::new(r.w as f64, r.h as f64),
    )
}

/// Makes a pop-up a bare rectangle at exactly `r`, over everything, menu bar
/// included. `through` lets clicks fall to the app below.
pub fn cover(window: &Window, r: Rect, through: bool) {
    let (Some(view), Some(w)) = (view(window), ns(window)) else {
        return;
    };
    w.setStyleMask(NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel);
    w.setAnimationBehavior(NSWindowAnimationBehavior::None);
    w.setHasShadow(false);
    w.setLevel(OVERLAY);
    w.setIgnoresMouseEvents(through);
    w.setFrame_display(flip(r), true);
    w.makeFirstResponder(Some(&view));
}

/// Takes a window's frame away and leaves only what it draws.
pub fn bare(window: &Window) {
    if let (Some(view), Some(w)) = (view(window), ns(window)) {
        w.setStyleMask(NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel);
        w.setAnimationBehavior(NSWindowAnimationBehavior::None);
        w.setHasShadow(false);
        w.makeFirstResponder(Some(&view));
    }
}

/// Moves and sizes a window, in the coordinates of `Display::r`.
pub fn set_frame(window: &Window, r: Rect) {
    if let Some(w) = ns(window) {
        w.setFrame_display(flip(r), true);
    }
}

/// The same for a window that is already drawn. It waits until GPUI is done
/// with the event: a size that changes while it holds the app never reaches it.
pub fn set_frame_next(window: &Window, r: Rect, cx: &App) {
    if let Some(w) = ns(window) {
        cx.spawn(async move |_| w.setFrame_display(flip(r), true))
            .detach();
    }
}

/// Keeps a window at its size. macOS enables the green button of a window that
/// cannot be resized from time to time, and it would fill the screen.
pub fn fix_size(window: &Window) {
    if let Some(w) = ns(window) {
        let size = w.frame().size;
        w.setMinSize(size);
        w.setMaxSize(size);
    }
}

pub fn set_opacity(window: &Window, a: f32) {
    if let Some(w) = ns(window) {
        w.setAlphaValue(a as f64);
    }
}

/// The pointer, also while it is outside our windows.
pub fn pointer() -> Pt {
    #[cfg(debug_assertions)]
    if let Some(at) = crate::probe::pointer() {
        return at;
    }
    let height = displays().first().map_or(0., |d| d.r.h);
    let at = NSEvent::mouseLocation();
    pt(at.x as f32, height - at.y as f32)
}

/// Colors in the window mean sRGB. Without this they are taken as the
/// display's own, which on a wide-gamut display makes every capture too vivid.
pub fn color_match(window: &Window) {
    let Some(layer) = view(window).and_then(|v| v.layer()) else {
        return;
    };
    if let Some(space) = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })) {
        let _: () = unsafe { msg_send![&*layer, setColorspace: &*space] };
    }
}

/// The opposite: colors are the display's own, as a picture of it has them.
pub fn color_raw(window: &Window) {
    if let Some(layer) = view(window).and_then(|v| v.layer()) {
        let none: Option<&CGColorSpace> = None;
        let _: () = unsafe { msg_send![&*layer, setColorspace: none] };
    }
}

fn event() -> Option<Retained<NSEvent>> {
    NSApplication::sharedApplication(MainThreadMarker::new()?).currentEvent()
}

/// Moves the window with the mouse until the button is released.
pub fn drag(window: &Window) {
    if let (Some(w), Some(event)) = (ns(window), event()) {
        w.performWindowDragWithEvent(&event);
    }
}

/// The steps of the scroll event being handled, up is above zero. A wheel has
/// no phases. A trackpad has, and goes on by itself after the fingers leave,
/// which does not count.
pub fn turn(wheel: &mut Wheel, e: &ScrollWheelEvent) -> isize {
    let by = match e.delta {
        ScrollDelta::Pixels(d) => f32::from(d.y),
        ScrollDelta::Lines(d) => d.y * 20.,
    };
    let event = event().filter(|e| e.r#type() == NSEventType::ScrollWheel);
    let first = match event {
        Some(e) if !e.momentumPhase().is_empty() => return 0,
        Some(e) if !e.phase().is_empty() => 15.,
        _ => 0.,
    };
    wheel.turn(by, first, Instant::now())
}

/// Whether the app shows in the Dock and in ⌘Tab: only while it has a window
/// somebody may want to come back to. GPUI turns it on at every start.
pub fn dock(on: bool) {
    #[cfg(debug_assertions)]
    let on = on && crate::probe::fake().is_none();
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm).setActivationPolicy(if on {
            NSApplicationActivationPolicy::Regular
        } else {
            NSApplicationActivationPolicy::Accessory
        });
    }
}

/// Frees windows that closed, a moment later so that nobody waits for it.
/// AppKit lets go of them and their buffers, 20 MB each, when the next event
/// comes, and none comes to an app in the background.
pub fn tidy(cx: &App) {
    let timer = cx.background_executor().timer(Duration::from_secs(1));
    cx.spawn(async move |_| {
        timer.await;
        let event = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::ApplicationDefined,
            CGPoint::ZERO,
            NSEventModifierFlags::empty(),
            0.,
            0,
            None,
            0,
            0,
            0,
        );
        if let (Some(event), Some(mtm)) = (event, MainThreadMarker::new()) {
            NSApplication::sharedApplication(mtm).postEvent_atStart(&event, false);
        }
    })
    .detach();
}

/// The field ended a composition on its own (a key the input method passed on
/// while still composing); the input method must start the next syllable fresh.
pub fn discard_marked_text() {
    let context = MainThreadMarker::new().and_then(NSTextInputContext::currentInputContext);
    if let Some(context) = context {
        context.discardMarkedText();
    }
}

/// GPUI 0.2.2 locks up when a window opens while another app is in front: told
/// that the window became key although it did not, it calls `resignKeyWindow`
/// with its own state locked, and that call comes back asking for the lock.
/// This answers such a message before GPUI sees it.
pub fn mend_key_windows() {
    type Told = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);
    static GPUI: OnceLock<Told> = OnceLock::new();
    extern "C-unwind" fn told(window: *mut AnyObject, sel: Sel, note: *mut AnyObject) {
        let key: bool = unsafe { msg_send![window, isKeyWindow] };
        if key {
            if let Some(gpui) = GPUI.get() {
                gpui(window, sel, note);
            }
        } else {
            let _: () = unsafe { msg_send![window, resignKeyWindow] };
        }
    }
    for name in [c"GPUIWindow", c"GPUIPanel"] {
        let method = AnyClass::get(name).and_then(|c| c.instance_method(sel!(windowDidBecomeKey:)));
        if let Some(method) = method {
            // Both have the signature AppKit gives every window notification.
            unsafe {
                let before = method.set_implementation(std::mem::transmute::<Told, Imp>(told));
                GPUI.get_or_init(|| std::mem::transmute::<Imp, Told>(before));
            }
        }
    }
}

/// Tells about pinches: the window under the fingers, and how much larger, 0.1
/// for a tenth. GPUI drops them. Tools for mice send them too, for ⌘ and the
/// wheel.
pub fn on_pinch(told: impl Fn(&NSWindow, f32) + 'static) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let seen = RcBlock::new(move |event: NonNull<NSEvent>| {
        // AppKit hands over a living event, and takes back the one to go on with.
        let e = unsafe { event.as_ref() };
        if let Some(window) = e.window(mtm) {
            told(&window, e.magnification() as f32);
        }
        event.as_ptr()
    });
    let monitor = unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::Magnify, &seen)
    };
    // It listens until the app quits.
    std::mem::forget(monitor);
}

/// GPUI hears a drag with the left button only. The other buttons go the same
/// way; it reads from the event which one it is.
pub fn hear_all_drags() {
    let Some(class) = AnyClass::get(c"GPUIView") else {
        return;
    };
    let Some(left) = class.instance_method(sel!(mouseDragged:)) else {
        return;
    };
    for sel in [sel!(rightMouseDragged:), sel!(otherMouseDragged:)] {
        // The three have the same signature.
        unsafe {
            objc2::ffi::class_addMethod(
                class as *const AnyClass as *mut AnyClass,
                sel,
                left.implementation(),
                c"v@:@".as_ptr(),
            );
        }
    }
}

/// Lets a window of this app that is not in front set the pointer's shape.
/// macOS has no public call for it.
pub fn cursor_in_background() {
    use objc2_core_foundation::{CFBoolean, CFString, CFType};
    extern "C" {
        fn CGSMainConnectionID() -> i32;
        fn CGSSetConnectionProperty(us: i32, to: i32, key: &CFString, value: &CFType) -> i32;
    }
    let key = CFString::from_static_str("SetsCursorInBackground");
    unsafe {
        let us = CGSMainConnectionID();
        CGSSetConnectionProperty(us, us, &key, CFBoolean::new(true));
    }
}
