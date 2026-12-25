//! What the window server knows: the windows on the screen, and where Vision
//! sees text in a picture of it.

use std::ffi::c_void;
use std::ptr::{null_mut, NonNull};

use objc2::rc::autoreleasepool;
use objc2::runtime::AnyObject;
use objc2::AnyThread;
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect, ConcreteType,
};
use objc2_core_graphics::{
    kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowNumber,
    kCGWindowOwnerName, kCGWindowOwnerPID, CGDirectDisplayID, CGDisplayBounds, CGError,
    CGGetActiveDisplayList, CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo,
    CGWindowListOption,
};
use objc2_core_video::{kCVPixelFormatType_32BGRA, CVPixelBuffer, CVPixelBufferCreateWithBytes};
use objc2_foundation::{NSArray, NSDictionary, NSProcessInfo};
use objc2_vision::{VNDetectTextRectanglesRequest, VNImageRequestHandler, VNRequest};

use crate::bitmap::Pix;
use crate::blocks::{Block, Kind};
use crate::geom::{rect, Rect};

/// A window a person can see.
#[derive(Clone, Debug)]
pub struct Window {
    pub id: u32,
    pub pid: i32,
    pub app: String,
    /// Global points, the primary display's top left is the origin.
    pub r: Rect,
    /// Larger is nearer.
    pub z: i32,
    pub layer: i32,
    pub radius: f32,
}

/// Window level of the menu bar.
pub(super) const MENU_BAR: i32 = 24;
const STATUS_ITEM: i32 = 25;
const POP_UP: i32 = 101;
const SCREEN_SAVER: i32 = 1000;

impl Window {
    fn is_menu_bar(&self) -> bool {
        self.layer == MENU_BAR && self.app == "Window Server"
    }
}

fn info<T: ConcreteType>(
    d: &CFDictionary<CFString, CFType>,
    key: &CFString,
) -> Option<CFRetained<T>> {
    d.get(key)?.downcast().ok()
}

fn number(d: &CFDictionary<CFString, CFType>, key: &CFString) -> Option<f64> {
    info::<CFNumber>(d, key)?.as_f64()
}

/// Points as the rest of the app counts them.
pub(super) fn from_cg(r: CGRect) -> Rect {
    rect(
        r.origin.x as f32,
        r.origin.y as f32,
        r.size.width as f32,
        r.size.height as f32,
    )
}

/// On-screen windows, front first, without our own overlay, invisible ones, the
/// desktop and system shields.
pub fn list() -> Vec<Window> {
    let shown = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let Some(all) = CGWindowListCopyWindowInfo(shown, kCGNullWindowID) else {
        return Vec::new();
    };
    // SAFETY: documented to be an array of dictionaries with string keys.
    let all: CFRetained<CFArray<CFDictionary<CFString, CFType>>> =
        unsafe { CFRetained::cast_unchecked(all) };
    let screens = displays();
    let round = window_radius();
    let us = std::process::id() as i32;
    let mut out: Vec<Window> = all
        .iter()
        .enumerate()
        .filter_map(|(i, d)| read(&d, (all.len() - i) as i32))
        .filter(|w| keep(w, us, &screens))
        .collect();
    let bars: Vec<Rect> = out
        .iter()
        .filter(|w| w.is_menu_bar())
        .map(|w| w.r)
        .collect();
    for w in &mut out {
        let square = w.layer == MENU_BAR || full_screen(w.r, &screens, &bars);
        w.radius = if square { 0. } else { round };
    }
    out
}

fn read(d: &CFDictionary<CFString, CFType>, z: i32) -> Option<Window> {
    // SAFETY: constant strings of the framework.
    let (id, pid, app, bounds, alpha, layer) = unsafe {
        (
            kCGWindowNumber,
            kCGWindowOwnerPID,
            kCGWindowOwnerName,
            kCGWindowBounds,
            kCGWindowAlpha,
            kCGWindowLayer,
        )
    };
    let mut r = CGRect::default();
    let bounds = info::<CFDictionary>(d, bounds)?;
    // SAFETY: `r` outlives the call.
    if !unsafe { CGRectMakeWithDictionaryRepresentation(Some(&bounds), &mut r) } {
        return None;
    }
    if number(d, alpha).is_some_and(|a| a < 0.01) {
        return None;
    }
    Some(Window {
        id: number(d, id)? as u32,
        pid: number(d, pid)? as i32,
        app: info::<CFString>(d, app).map_or(String::new(), |s| s.to_string()),
        r: from_cg(r),
        z,
        layer: number(d, layer)? as i32,
        radius: 0.,
    })
}

fn keep(w: &Window, us: i32, screens: &[Rect]) -> bool {
    // The Dock and helper apps cover the whole display with a clear window; its
    // bounds say nothing about what is drawn in it.
    let sheet = w.layer != 0 && screens.iter().any(|s| w.r.covers(*s, 1.));
    let ours = w.pid == us && w.layer >= POP_UP;
    let system = w.app == "Window Server" && !w.is_menu_bar();
    let tiny = w.r.w < 16. || w.r.h < 16.;
    !(sheet || ours || system || tiny || w.layer < 0 || w.layer >= SCREEN_SAVER)
}

/// Fills the display, or all of it below a camera notch where the menu bar would be.
fn full_screen(r: Rect, screens: &[Rect], bars: &[Rect]) -> bool {
    screens.iter().any(|s| {
        let wide = r.x <= s.x && r.right() >= s.right() && r.bottom() >= s.bottom();
        let bar = bars.iter().any(|b| !b.intersect(*s).is_empty());
        r.covers(*s, 0.) || wide && !bar && r.y - s.y < 50. && r.y >= s.y
    })
}

fn displays() -> Vec<Rect> {
    let mut ids = [0 as CGDirectDisplayID; 16];
    let mut n = 0;
    // SAFETY: room for as many as it is told.
    let e = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut n) };
    if e != CGError::Success {
        return Vec::new();
    }
    ids[..n as usize]
        .iter()
        .map(|&id| from_cg(CGDisplayBounds(id)))
        .collect()
}

/// No call tells another app's corner radius. An unshown window of our own has
/// 16 pt on macOS 27, with or without a toolbar; up to macOS 15 it was 10.
fn window_radius() -> f32 {
    match NSProcessInfo::processInfo()
        .operatingSystemVersion()
        .majorVersion
    {
        ..=15 => 10.,
        _ => 16.,
    }
}

/// Blocks for the screen itself, its menu bar and its windows, in the display's
/// own coordinates, cut to the display.
pub fn blocks(windows: &[Window], display: Rect) -> Vec<Block> {
    let local = |r: Rect| r.intersect(display).shift(-display.x, -display.y);
    let whole = Block::new(Kind::Screen, local(display), -1);
    let bar = windows
        .iter()
        .find(|w| w.is_menu_bar() && !local(w.r).is_empty());
    let rest = windows.iter().filter_map(|w| {
        let r = local(w.r);
        if r.is_empty() {
            return None;
        }
        // Menu bar icons are windows of their own, but a person sees parts of the bar.
        if let Some(bar) = bar.filter(|b| w.layer == STATUS_ITEM && b.r.covers(w.r, 1.)) {
            return Some(Block::new(Kind::Control, r, bar.z));
        }
        let menu = w.is_menu_bar();
        Some(Block {
            window: (!menu).then_some(w.id),
            radius: w.radius,
            ..Block::new(if menu { Kind::MenuBar } else { Kind::Window }, r, w.z)
        })
    });
    std::iter::once(whole).chain(rest).collect()
}

/// Boxes around the text lines of a picture with `k` pixels per point, in points.
pub fn text_lines(p: Pix, k: f32) -> Vec<Rect> {
    let Some(base) = NonNull::new(p.data.as_ptr() as *mut c_void) else {
        return Vec::new();
    };
    if p.w == 0 || p.h == 0 {
        return Vec::new();
    }
    autoreleasepool(|_| {
        let mut buf: *mut CVPixelBuffer = null_mut();
        // SAFETY: the pixels outlive the request, which only reads them and ends
        // before this function does.
        let made = unsafe {
            CVPixelBufferCreateWithBytes(
                None,
                p.w as usize,
                p.h as usize,
                kCVPixelFormatType_32BGRA,
                base,
                p.w as usize * 4,
                None,
                null_mut(),
                None,
                NonNull::from(&mut buf),
            )
        };
        let Some(buf) = NonNull::new(buf).filter(|_| made == 0) else {
            return Vec::new();
        };
        // SAFETY: a created buffer comes retained; an empty dictionary has no wrong values.
        let (buf, find) = unsafe {
            (
                CFRetained::from_raw(buf),
                VNDetectTextRectanglesRequest::new(),
            )
        };
        let handler = unsafe {
            VNImageRequestHandler::initWithCVPixelBuffer_options(
                VNImageRequestHandler::alloc(),
                &buf,
                &NSDictionary::<_, AnyObject>::new(),
            )
        };
        let one: &VNRequest = &find;
        if handler
            .performRequests_error(&NSArray::from_slice(&[one]))
            .is_err()
        {
            return Vec::new();
        }
        let (w, h) = (p.w as f32 / k, p.h as f32 / k);
        // SAFETY: plain reads of a finished request.
        let found = unsafe { find.results() };
        found
            .into_iter()
            .flatten()
            .map(|o| {
                // Vision counts from the bottom left, in parts of the picture.
                let r = from_cg(unsafe { o.boundingBox() });
                rect(r.x * w, (1. - r.bottom()) * h, r.w * w, r.h * h)
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = rect(0., 0., 1440., 900.);

    fn w(app: &str, layer: i32, r: Rect) -> Window {
        Window {
            id: 3,
            pid: 10,
            app: app.into(),
            r,
            z: 1,
            layer,
            radius: 10.,
        }
    }

    #[test]
    fn keeps_what_a_person_sees_as_a_window() {
        let small = rect(100., 100., 300., 200.);
        let kept = |w: &Window, us: i32| keep(w, us, &[SCREEN]);
        assert!(kept(&w("Notes", 0, small), 1));
        assert!(kept(&w("Notes", 0, SCREEN), 1));
        assert!(kept(&w("Us", 0, small), 10));
        assert!(!kept(&w("Us", 101, small), 10));
        assert!(kept(&w("Menu", 101, small), 1));
        assert!(!kept(&w("Dock", 20, SCREEN), 1));
        assert!(kept(&w("Window Server", 24, rect(0., 0., 1440., 30.)), 1));
        assert!(!kept(&w("Window Server", 25, small), 1));
        assert!(!kept(&w("Notes", 0, rect(0., 0., 1., 1.)), 1));
        assert!(!kept(&w("loginwindow", 2000, small), 1));
    }

    #[test]
    fn a_window_below_the_notch_is_full_screen_only_without_a_menu_bar() {
        let below = rect(0., 38., 1440., 862.);
        assert!(full_screen(SCREEN, &[SCREEN], &[]));
        assert!(full_screen(below, &[SCREEN], &[]));
        assert!(!full_screen(below, &[SCREEN], &[rect(0., 0., 1440., 38.)]));
        assert!(!full_screen(rect(0., 38., 1400., 862.), &[SCREEN], &[]));
    }

    #[test]
    fn blocks_are_cut_to_their_display() {
        let display = SCREEN.shift(-1440., 100.);
        let all = [
            w("Notes", 0, rect(-100., 200., 300., 300.)),
            w("Notes", 0, rect(500., 200., 300., 300.)),
            w("Clock", 25, rect(-60., 100., 40., 30.)),
            Window {
                z: 9,
                ..w("Window Server", 24, rect(-1440., 100., 1440., 30.))
            },
        ];
        let got: Vec<_> = blocks(&all, display)
            .into_iter()
            .map(|b| (b.kind, b.r, b.z, b.window))
            .collect();
        assert_eq!(
            got,
            [
                (Kind::Screen, SCREEN, -1, None),
                (Kind::Window, rect(1340., 100., 100., 300.), 1, Some(3)),
                (Kind::Control, rect(1380., 0., 40., 30.), 9, None),
                (Kind::MenuBar, rect(0., 0., 1440., 30.), 9, None),
            ]
        );
    }

    #[test]
    fn no_pixels_have_no_text() {
        assert!(text_lines(Pix::new(0, 0, &[]), 2.).is_empty());
    }
}
