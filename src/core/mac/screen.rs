//! Displays and pictures of them, with ScreenCaptureKit.

use std::ptr::NonNull;
use std::sync::Mutex;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::AllocAnyThread;
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGError, CGEvent,
    CGGetActiveDisplayList, CGImage, CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCCaptureResolutionType, SCContentFilter, SCDisplay, SCRunningApplication, SCScreenshotManager,
    SCShareableContent, SCStreamConfiguration,
};

use super::{wait, Moved};
use crate::geom::{pt, rect, Pt, Rect};

/// One screen. `r` is in points with the primary display's top left as origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    pub id: CGDirectDisplayID,
    pub r: Rect,
    /// Pixels per point.
    pub k: f32,
}

/// The connected displays, the primary one first.
pub fn displays() -> Vec<Display> {
    let mut ids = [0; 16];
    let mut n = 0;
    if unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut n) }
        != CGError::Success
    {
        return Vec::new();
    }
    ids[..n as usize]
        .iter()
        .map(|&id| {
            let mode = CGDisplayCopyDisplayMode(id);
            let width = CGDisplayMode::width(mode.as_deref()).max(1);
            Display {
                id,
                r: from_cg(CGDisplayBounds(id)),
                k: CGDisplayMode::pixel_width(mode.as_deref()).max(width) as f32 / width as f32,
            }
        })
        .collect()
}

/// Where the pointer is, in the coordinates of `Display::r`.
pub fn pointer() -> Pt {
    let at = CGEvent::location(CGEvent::new(None).as_deref());
    pt(at.x as f32, at.y as f32)
}

pub(crate) fn from_cg(r: CGRect) -> Rect {
    rect(
        r.origin.x as f32,
        r.origin.y as f32,
        r.size.width as f32,
        r.size.height as f32,
    )
}

pub(crate) fn to_cg(r: Rect) -> CGRect {
    CGRect::new(
        CGPoint::new(r.x as f64, r.y as f64),
        CGSize::new(r.w as f64, r.h as f64),
    )
}

/// Whether macOS lets us read the screen. Does not ask.
pub fn allowed() -> bool {
    CGPreflightScreenCaptureAccess()
}

/// Asks for the permission; macOS shows its own dialog the first time only.
pub fn ask() -> bool {
    CGRequestScreenCaptureAccess()
}

/// A picture as macOS made it, in the display's own colors.
#[derive(Clone)]
pub struct Shot(pub CFRetained<CGImage>);

// A CGImage never changes after it is made.
unsafe impl Send for Shot {}
unsafe impl Sync for Shot {}

/// What can be captured. Reading it takes about 40 ms, so the last answer is
/// kept: the entry for a display stays valid until the display goes away.
static CONTENT: Mutex<Option<Moved<Retained<SCShareableContent>>>> = Mutex::new(None);

pub(super) fn content() -> Result<Retained<SCShareableContent>, String> {
    let found = wait("shareable content", |done| {
        let block = RcBlock::new(move |c: *mut SCShareableContent, e: *mut NSError| {
            done(unsafe { Retained::retain(c) }.ok_or_else(|| reason(e)));
        });
        unsafe {
            // Only what is on the screen: with hidden windows it takes seconds.
            SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(false, true, &block)
        };
    })??;
    *lock() = Some(Moved(found.clone()));
    Ok(found)
}

fn lock() -> std::sync::MutexGuard<'static, Option<Moved<Retained<SCShareableContent>>>> {
    CONTENT.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn reason(e: *mut NSError) -> String {
    match unsafe { e.as_ref() } {
        Some(e) => format!("{} ({})", e.localizedDescription(), e.code()),
        None => "unknown error".into(),
    }
}

fn find_display(
    id: CGDirectDisplayID,
    ours: bool,
) -> Result<(Retained<SCDisplay>, Option<Retained<SCRunningApplication>>), String> {
    let search = |c: &SCShareableContent| {
        let d = unsafe { c.displays() }
            .iter()
            .find(|d| unsafe { d.displayID() } == id)?;
        let us = unsafe { c.applications() }
            .iter()
            .find(|a| unsafe { a.processID() } == std::process::id() as i32);
        Some((d, us))
    };
    // Our own windows come and go, so leaving them out needs a fresh list.
    if !ours {
        if let Some(hit) = lock().as_ref().and_then(|c| search(&c.0)) {
            return Ok(hit);
        }
    }
    search(&*content()?).ok_or_else(|| format!("display {id} is gone"))
}

/// Takes a picture of a display, or of `area` in points from its top left.
/// `ours` leaves this app's own windows out. Blocks for about 55 ms.
pub fn shoot(d: &Display, area: Option<Rect>, ours: bool) -> Result<Shot, String> {
    let take = || {
        let (display, us) = find_display(d.id, ours)?;
        let filter = unsafe {
            match us.filter(|_| ours) {
                Some(us) => {
                    SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                        SCContentFilter::alloc(),
                        &display,
                        &NSArray::from_retained_slice(&[us]),
                        &NSArray::new(),
                    )
                }
                None => SCContentFilter::initWithDisplay_excludingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    &NSArray::new(),
                ),
            }
        };
        let cfg = config(area.unwrap_or(rect(0., 0., d.r.w, d.r.h)), d.k);
        if let Some(area) = area {
            unsafe { cfg.setSourceRect(to_cg(area)) };
        }
        capture(&filter, &cfg)
    };
    take().or_else(|_| {
        // The display list may be from before a display was replaced.
        *lock() = None;
        take()
    })
}

fn config(size: Rect, k: f32) -> Retained<SCStreamConfiguration> {
    let cfg = unsafe { SCStreamConfiguration::new() };
    unsafe {
        cfg.setWidth((size.w * k).round().max(1.) as usize);
        cfg.setHeight((size.h * k).round().max(1.) as usize);
        cfg.setShowsCursor(false);
        cfg.setCaptureResolution(SCCaptureResolutionType::Best);
    }
    cfg
}

fn capture(filter: &SCContentFilter, cfg: &SCStreamConfiguration) -> Result<Shot, String> {
    wait("screenshot", |done| {
        let block = RcBlock::new(move |image: *mut CGImage, e: *mut NSError| {
            done(
                NonNull::new(image)
                    .map(|p| Shot(unsafe { CFRetained::retain(p) }))
                    .ok_or_else(|| reason(e)),
            );
        });
        unsafe {
            SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                filter,
                cfg,
                Some(&block),
            )
        };
    })?
}

/// Takes one window by itself, the parts behind other windows included, with
/// clear corners and no shadow.
pub fn shoot_window(id: u32, k: f32) -> Result<Shot, String> {
    let content = content()?;
    let window = unsafe { content.windows() }
        .iter()
        .find(|w| unsafe { w.windowID() } == id)
        .ok_or("the window is gone")?;
    let filter = unsafe {
        SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window)
    };
    let cfg = config(from_cg(unsafe { filter.contentRect() }), k);
    unsafe {
        cfg.setIgnoreShadowsSingleWindow(true);
        cfg.setShouldBeOpaque(false);
    }
    capture(&filter, &cfg)
}

/// Loads ScreenCaptureKit, so the first shortcut is as fast as the next ones.
pub fn warm_up() {
    if let (true, Some(d)) = (allowed(), displays().first()) {
        let _ = shoot(d, Some(rect(0., 0., 8., 8.)), false);
    }
}
