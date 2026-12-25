//! Permissions, the clipboard, login items, and the few things done to other
//! apps.

use std::path::Path;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{Bool, ProtocolObject};
use objc2_app_kit::{
    NSApplicationActivationOptions, NSPasteboard, NSPasteboardItem, NSPasteboardTypeFileURL,
    NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardWriting, NSRunningApplication,
    NSWorkspace,
};
use objc2_application_services::{kAXTrustedCheckOptionPrompt, AXIsProcessTrustedWithOptions};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFString, CGPoint};
use objc2_core_graphics::{
    CGEvent, CGEventTapLocation, CGPreflightPostEventAccess, CGScrollEventUnit,
    CGWarpMouseCursorPosition,
};
use objc2_foundation::{NSArray, NSData, NSString, NSURL};
use objc2_service_management::{SMAppService, SMAppServiceStatus};

use crate::geom::Pt;

/// Shows macOS's own Accessibility dialog.
pub fn ask_accessibility() {
    let prompt = unsafe { kAXTrustedCheckOptionPrompt };
    let options =
        CFDictionary::<CFString, CFBoolean>::from_slices(&[prompt], &[CFBoolean::new(true)]);
    unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Privacy {
    Screen,
    Accessibility,
    Microphone,
}

/// Opens the page of System Settings where a permission is changed.
pub fn open_privacy(what: Privacy) {
    let page = match what {
        Privacy::Screen => "ScreenCapture",
        Privacy::Accessibility => "Accessibility",
        Privacy::Microphone => "Microphone",
    };
    let url = NSString::from_str(&format!(
        "x-apple.systempreferences:com.apple.preference.security?Privacy_{page}"
    ));
    if let Some(url) = NSURL::URLWithString(&url) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

/// Asks for the microphone when macOS has not been asked yet; `false` when it
/// was refused before and only System Settings can change that.
pub fn ask_microphone() -> bool {
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
        return false;
    };
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(audio) } {
        AVAuthorizationStatus::Authorized => true,
        AVAuthorizationStatus::NotDetermined => {
            unsafe {
                AVCaptureDevice::requestAccessForMediaType_completionHandler(
                    audio,
                    &RcBlock::new(|_: Bool| {}),
                )
            };
            true
        }
        _ => false,
    }
}

/// The clipboard; a test run (see `probe`) gets one of its own.
fn board() -> Retained<NSPasteboard> {
    #[cfg(debug_assertions)]
    if std::env::var_os("MC_PROBE").is_some() {
        let name = format!("my-capture.probe.{}", std::process::id());
        return NSPasteboard::pasteboardWithName(&NSString::from_str(&name));
    }
    NSPasteboard::generalPasteboard()
}

/// Gives the clipboard of a test run back to the system.
#[cfg(debug_assertions)]
pub fn drop_board() {
    if std::env::var_os("MC_PROBE").is_some() {
        let _: () = unsafe { objc2::msg_send![&*board(), releaseGlobally] };
    }
}

fn paste(fill: impl FnOnce(&NSPasteboardItem) -> bool) -> Result<(), String> {
    let board = board();
    let item = NSPasteboardItem::new();
    if !fill(&item) {
        return Err("nothing to copy".into());
    }
    board.clearContents();
    let item: Retained<ProtocolObject<dyn NSPasteboardWriting>> =
        ProtocolObject::from_retained(item);
    if board.writeObjects(&NSArray::from_retained_slice(&[item])) {
        Ok(())
    } else {
        Err("the clipboard refused it".into())
    }
}

pub fn copy_text(text: &str) -> Result<(), String> {
    paste(|item| {
        item.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
    })
}

pub fn copy_png(png: &[u8]) -> Result<(), String> {
    paste(|item| item.setData_forType(&NSData::with_bytes(png), unsafe { NSPasteboardTypePNG }))
}

/// Copies a movie as a file, and a GIF also as a picture, so both a folder and
/// a chat window take it.
pub fn copy_file(path: &Path) -> Result<(), String> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let url = url.absoluteString().ok_or("no URL")?;
    let gif = path.extension().is_some_and(|e| e == "gif");
    let data = if gif { std::fs::read(path).ok() } else { None };
    paste(|item| {
        if let Some(data) = data {
            item.setData_forType(
                &NSData::with_bytes(&data),
                &NSString::from_str("com.compuserve.gif"),
            );
        }
        item.setString_forType(&url, unsafe { NSPasteboardTypeFileURL })
    })
}

/// What is on the clipboard, for the tests.
#[cfg(debug_assertions)]
pub fn pasted() -> String {
    let board = board();
    let kinds: Vec<String> = board
        .types()
        .map(|t| t.iter().map(|t| t.to_string()).collect())
        .unwrap_or_default();
    let text = board.stringForType(unsafe { NSPasteboardTypeString });
    match (text, board.dataForType(unsafe { NSPasteboardTypePNG })) {
        (Some(text), _) => format!("text {text:?}"),
        // Width and height are at the front of every PNG.
        (_, Some(png)) => {
            let head = png.to_vec();
            let n = |i: usize| {
                head.get(i..i + 4)
                    .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
            };
            format!("png {:?}x{:?}", n(16).unwrap_or(0), n(20).unwrap_or(0))
        }
        _ => format!("{kinds:?}"),
    }
}

/// Shows a file in the Finder.
pub fn reveal(path: &Path) {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSWorkspace::sharedWorkspace()
        .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
}

/// Whether the app opens at login. Only a bundled app can.
pub fn opens_at_login() -> bool {
    unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled }
}

pub fn open_at_login(on: bool) -> Result<(), String> {
    let service = unsafe { SMAppService::mainAppService() };
    let done = if on {
        unsafe { service.registerAndReturnError() }
    } else {
        unsafe { service.unregisterAndReturnError() }
    };
    done.map_err(|e| e.localizedDescription().to_string())
}

/// Whether we may scroll another app's window. Comes with Accessibility.
pub fn may_scroll() -> bool {
    CGPreflightPostEventAccess()
}

/// Scrolls whatever is under the pointer down by `points`.
pub fn scroll(points: i32) {
    let event = CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 1, -points, 0, 0);
    CGEvent::post(CGEventTapLocation::HIDEventTap, event.as_deref());
}

pub fn move_pointer(to: Pt) {
    CGWarpMouseCursorPosition(CGPoint::new(to.x as f64, to.y as f64));
}

/// The app in front, to give the focus back to.
#[derive(Clone)]
pub struct Front(Retained<NSRunningApplication>);

impl Front {
    /// None when it is this app.
    pub fn now() -> Option<Front> {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        (app.processIdentifier() != std::process::id() as i32).then_some(Front(app))
    }

    pub fn activate(&self) {
        if !self.0.isTerminated() {
            self.0
                .activateWithOptions(NSApplicationActivationOptions::empty());
        }
    }
}
