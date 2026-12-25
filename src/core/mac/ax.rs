//! Blocks from the accessibility tree, which knows names and scroll areas.

use std::collections::VecDeque;
use std::ptr::{null, NonNull};
use std::sync::Mutex;
use std::thread;
use std::time::Instant;

use objc2::rc::autoreleasepool;
use objc2_app_kit::NSRunningApplication;
use objc2_application_services::{
    AXCopyMultipleAttributeOptions, AXError, AXIsProcessTrusted, AXUIElement, AXValue, AXValueType,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};

use super::windows::{from_cg, Window, MENU_BAR};
use crate::blocks::{Block, Kind};
use crate::geom::Rect;

/// Whether the user has allowed accessibility; never asks.
pub fn trusted() -> bool {
    // SAFETY: no arguments.
    unsafe { AXIsProcessTrusted() }
}

/// Reads the visible part of each window's tree until `until`, apps in parallel,
/// outer levels first so an early stop still leaves the big blocks. Coordinates
/// and z as in `windows::blocks`.
pub fn blocks(windows: &[Window], display: Rect, until: Instant) -> Vec<Block> {
    if !trusted() {
        return Vec::new();
    }
    // Asking ourselves would wait for our own main thread.
    let us = std::process::id() as i32;
    let mut seen: Vec<&Window> = windows
        .iter()
        .filter(|w| w.pid != us && w.layer < MENU_BAR)
        .filter(|w| !w.r.intersect(display).is_empty())
        .filter(|w| !windows.iter().any(|o| o.z > w.z && o.r.covers(w.r, 0.)))
        .collect();
    seen.sort_by_key(|w| w.pid);
    thread::scope(|s| {
        let apps: Vec<_> = seen
            .chunk_by(|a, b| a.pid == b.pid)
            .map(|of| s.spawn(move || autoreleasepool(|_| app(of, display, until))))
            .collect();
        apps.into_iter()
            .flat_map(|a| a.join().unwrap_or_default())
            .collect()
    })
}

/// What one request tells about an element.
struct Node<T> {
    role: String,
    subrole: String,
    /// Global points.
    r: Rect,
    kids: Vec<T>,
}

type Element = CFRetained<AXUIElement>;

fn app(windows: &[&Window], display: Rect, until: Instant) -> Vec<Block> {
    let pid = windows[0].pid;
    // SAFETY: any number is allowed; a dead process answers with an error.
    let app = unsafe { AXUIElement::new_application(pid) };
    if !limit(&app, until) {
        return Vec::new();
    }
    ask_electron(&app, pid);
    // Reading its role is what makes a Chromium app build the tree of its pages.
    let Some([_, Some(all)]) = attributes(&app, ["AXRole", "AXWindows"]) else {
        return Vec::new();
    };
    let read = |e: &Element| limit(e, until).then(|| read(e)).flatten();
    let mut left = windows.to_vec();
    let roots = elements(all)
        .iter()
        .filter_map(|e| {
            let node = read(e)?;
            // No public call tells the window number of an element.
            let same = |w: &&Window| w.r.covers(node.r, 2.) && node.r.covers(w.r, 2.);
            Some((left.remove(left.iter().position(same)?), node))
        })
        .collect();
    walk(roots, display, until, read)
}

/// Older Electron apps build their tree only for a client that says so, about
/// two seconds later. Once per app, since saying it again starts the wait anew.
fn ask_electron(app: &AXUIElement, pid: i32) {
    static ASKED: Mutex<Vec<i32>> = Mutex::new(Vec::new());
    {
        let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        if asked.contains(&pid) {
            return;
        }
        asked.push(pid);
    }
    let running = NSRunningApplication::runningApplicationWithProcessIdentifier(pid);
    let path = running.and_then(|a| a.bundleURL()?.path());
    let electron = path.is_some_and(|p| {
        std::path::Path::new(&p.to_string())
            .join("Contents/Frameworks/Electron Framework.framework")
            .exists()
    });
    if electron {
        let name = CFString::from_static_str("AXManualAccessibility");
        // SAFETY: a boolean attribute; an app that does not know it refuses.
        unsafe { app.set_attribute_value(&name, CFBoolean::new(true)) };
    }
}

/// Lets a request take only the time that is left; false when none is.
fn limit(e: &AXUIElement, until: Instant) -> bool {
    let left = until.saturating_duration_since(Instant::now());
    // SAFETY: a local setting of this reference.
    !left.is_zero() && unsafe { e.set_messaging_timeout(left.as_secs_f32()) } == AXError::Success
}

/// One request for several attributes; those the element does not have are None.
fn attributes<const N: usize>(
    e: &AXUIElement,
    names: [&'static str; N],
) -> Option<[Option<CFRetained<CFType>>; N]> {
    let names = CFArray::from_retained_objects(&names.map(CFString::from_static_str));
    let mut out: *const CFArray = null();
    // SAFETY: an array of strings goes in, and what comes out is ours to release.
    let out = unsafe {
        let e = e.copy_multiple_attribute_values(
            names.as_opaque(),
            AXCopyMultipleAttributeOptions(0),
            NonNull::from(&mut out),
        );
        let out = NonNull::new(out.cast_mut()).map(|a| CFRetained::from_raw(a));
        out.filter(|_| e == AXError::Success)?
    };
    // SAFETY: every entry is a CF object: the value, or the error in its place.
    let out: CFRetained<CFArray<CFType>> = unsafe { CFRetained::cast_unchecked(out) };
    Some(std::array::from_fn(|i| {
        let value = out.get(i)?;
        let failed = value
            .downcast_ref::<AXValue>()
            // SAFETY: a plain read.
            .is_some_and(|v| unsafe { v.r#type() } == AXValueType::AXError);
        (!failed).then_some(value)
    }))
}

fn elements(list: CFRetained<CFType>) -> Vec<Element> {
    let Ok(list) = list.downcast::<CFArray>() else {
        return Vec::new();
    };
    // SAFETY: arrays hold CF objects; the kind of each is checked below.
    let list: CFRetained<CFArray<CFType>> = unsafe { CFRetained::cast_unchecked(list) };
    list.iter().filter_map(|e| e.downcast().ok()).collect()
}

fn read(e: &Element) -> Option<Node<Element>> {
    let names = [
        "AXRole",
        "AXSubrole",
        "AXPosition",
        "AXSize",
        "AXChildren",
        "AXVisibleRows",
        "AXVisibleChildren",
    ];
    attributes(e, names).map(node)
}

fn node(
    [role, subrole, at, size, kids, rows, shown]: [Option<CFRetained<CFType>>; 7],
) -> Node<Element> {
    let text = |v: Option<CFRetained<CFType>>| {
        v.and_then(|v| v.downcast::<CFString>().ok())
            .map_or(String::new(), |s| s.to_string())
    };
    let mut r = CGRect::default();
    // SAFETY: the structure matches the type asked for, and any other is refused.
    unsafe {
        let point: NonNull<CGPoint> = NonNull::from(&mut r.origin);
        let extent: NonNull<CGSize> = NonNull::from(&mut r.size);
        for (v, kind, to) in [
            (at, AXValueType::CGPoint, point.cast()),
            (size, AXValueType::CGSize, extent.cast()),
        ] {
            if let Some(v) = v.and_then(|v| v.downcast::<AXValue>().ok()) {
                v.value(kind, to);
            }
        }
    }
    // A long table lists thousands of rows, few of them on the screen.
    let kids = [rows, shown, kids]
        .into_iter()
        .flatten()
        .map(elements)
        .find(|k| !k.is_empty());
    Node {
        role: text(role),
        subrole: text(subrole),
        r: from_cg(r),
        kids: kids.unwrap_or_default(),
    }
}

/// Deeper than any real page nests.
const DEEP: u32 = 80;
/// Elements of one app.
const MANY: usize = 6000;
/// Text taller than this has more than one line.
const LINE: f32 = 30.;
/// Space on either side of text; its frame already has some above and below.
const AIR: f32 = 6.;

/// An element still to be read.
struct Next<T> {
    e: T,
    window: usize,
    /// The part of the display its container shows.
    clip: Rect,
    /// The nearest block around it.
    parent: Option<usize>,
    depth: u32,
}

/// Goes through the trees level by level. `read` answers None for an element
/// that is gone, or when the time is up.
fn walk<T>(
    roots: Vec<(&Window, Node<T>)>,
    display: Rect,
    until: Instant,
    read: impl Fn(&T) -> Option<Node<T>>,
) -> Vec<Block> {
    let local = |r: Rect| r.shift(-display.x, -display.y);
    let mut out: Vec<Block> = Vec::new();
    // For each block, whether it holds text, whether anything else, and its clip.
    let mut holds: Vec<(bool, bool, Rect)> = Vec::new();
    let mut next = VecDeque::new();
    let mut zs = Vec::new();
    for (i, (w, node)) in roots.into_iter().enumerate() {
        zs.push(w.z);
        let clip = w.r.intersect(display);
        next.extend(node.kids.into_iter().map(|e| Next {
            e,
            window: i,
            clip,
            parent: None,
            depth: 1,
        }));
    }
    let mut count = 0;
    while let Some(n) = next.pop_front() {
        count += 1;
        if count > MANY || Instant::now() >= until {
            break;
        }
        let Some(node) = read(&n.e) else {
            continue;
        };
        let text = matches!(node.role.as_str(), "AXStaticText" | "AXLink");
        if let Some(h) = n.parent.map(|p| &mut holds[p]) {
            h.0 |= text;
            h.1 |= !text;
        }
        let r = node.r.intersect(n.clip);
        // Some containers have no size of their own but show what is in them.
        let sizeless = node.r.is_empty();
        if r.is_empty() && !sizeless || matches!(node.role.as_str(), "AXScrollBar" | "AXSplitter") {
            continue;
        }
        let mut parent = n.parent;
        if let Some(kind) = kind(&node.role, &node.subrole, node.r).filter(|_| !sizeless) {
            let air = match kind {
                Kind::Line | Kind::Title | Kind::Paragraph => AIR,
                _ => 0.,
            };
            let r = local(r.grow(air, 0.).intersect(n.clip));
            let b = Block {
                scrolls: kind == Kind::Body,
                ..Block::new(kind, r, zs[n.window])
            };
            let twin = |o: &Block| o.r.covers(b.r, 1.) && b.r.covers(o.r, 1.);
            if kind != Kind::Group || !parent.is_some_and(|p| twin(&out[p])) {
                parent = Some(out.len());
                out.push(b);
                holds.push((false, false, n.clip));
            }
        }
        if n.depth < DEEP {
            let clip = if node.role == "AXScrollArea" && !sizeless {
                r
            } else {
                n.clip
            };
            next.extend(node.kids.into_iter().map(|e| Next {
                e,
                window: n.window,
                clip,
                parent,
                depth: n.depth + 1,
            }));
        }
    }
    // Browsers give a paragraph as a group of texts and links.
    for (b, (text, other, clip)) in out.iter_mut().zip(holds) {
        if b.kind == Kind::Group && text && !other {
            b.kind = if b.r.h > LINE {
                Kind::Paragraph
            } else {
                Kind::Line
            };
            b.r = b.r.grow(AIR, 0.).intersect(local(clip));
        }
    }
    out
}

/// None for elements that are no block of their own, though they may hold some.
fn kind(role: &str, subrole: &str, r: Rect) -> Option<Kind> {
    Some(match role {
        "AXHeading" => Kind::Title,
        "AXStaticText" if r.h > LINE => Kind::Paragraph,
        "AXStaticText" => Kind::Line,
        "AXTable" | "AXOutline" | "AXGrid" => Kind::Table,
        "AXRow" => Kind::Row,
        "AXImage" => Kind::Image,
        "AXList" => Kind::List,
        "AXScrollArea" | "AXWebArea" => Kind::Body,
        "AXButton"
            if matches!(
                subrole,
                "AXCloseButton" | "AXMinimizeButton" | "AXZoomButton" | "AXFullScreenButton"
            ) =>
        {
            return None
        }
        // An editor is a text field as large as its window.
        "AXTextArea" if r.h > 60. => Kind::Group,
        "AXButton" | "AXTextField" | "AXTextArea" | "AXCheckBox" | "AXRadioButton"
        | "AXPopUpButton" | "AXMenuButton" | "AXComboBox" | "AXSlider" | "AXIncrementor"
        | "AXColorWell" | "AXDateField" | "AXTimeField" | "AXSwitch" => Kind::Control,
        // A link in running text is part of its line, a linked card is not.
        "AXLink" if r.h > 40. => Kind::Group,
        "AXGroup" if matches!(subrole, "AXCodeStyleGroup" | "AXPreformattedStyleGroup") => {
            // Code within a sentence is part of its line.
            return (r.h > LINE).then_some(Kind::Code);
        }
        "AXGroup" | "AXToolbar" | "AXTabGroup" | "AXSplitGroup" | "AXRadioGroup" | "AXSheet"
        | "AXPopover" | "AXDrawer" => Kind::Group,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::rect;
    use std::time::Duration;

    fn n(role: &str, r: Rect, kids: &[usize]) -> Node<usize> {
        Node {
            role: role.into(),
            subrole: String::new(),
            r,
            kids: kids.to_vec(),
        }
    }

    /// Walks `tree` in a window at (100, 50) on a display that starts at (0, 20);
    /// node 0 is the window.
    fn walked(tree: &[Node<usize>], read: impl Fn(usize) -> bool) -> Vec<(Kind, Rect)> {
        let w = Window {
            id: 7,
            pid: 1,
            app: String::new(),
            r: rect(100., 50., 400., 300.),
            z: 5,
            layer: 0,
            radius: 10.,
        };
        let copy = |i: usize| {
            let t = &tree[i];
            n(&t.role, t.r, &t.kids)
        };
        let out = walk(
            vec![(&w, copy(0))],
            rect(0., 20., 450., 500.),
            Instant::now() + Duration::from_secs(60),
            |&i| read(i).then(|| copy(i)),
        );
        assert!(out.iter().all(|b| b.z == 5 && b.window.is_none()));
        out.iter().map(|b| (b.kind, b.r)).collect()
    }

    fn page() -> Vec<Node<usize>> {
        let all = rect(100., 50., 400., 300.);
        vec![
            n("AXWindow", all, &[1]),
            n("AXGroup", all, &[2, 9]),
            n("AXScrollArea", rect(100., 80., 400., 200.), &[3]),
            n("AXGroup", rect(100., 80., 400., 200.), &[4, 7, 8]),
            // A paragraph of texts and a link.
            n("AXGroup", rect(120., 100., 200., 40.), &[5, 6]),
            n("AXStaticText", rect(120., 100., 200., 20.), &[]),
            n("AXLink", rect(120., 120., 50., 20.), &[]),
            // Scrolled out of its area, though still inside the window.
            n("AXImage", rect(120., 285., 50., 50.), &[]),
            // Cut by the end of the area and by the end of the display.
            n("AXImage", rect(420., 260., 60., 60.), &[]),
            n("AXGroup", rect(0., 0., 0., 0.), &[10]),
            n("AXButton", rect(110., 300., 60., 24.), &[]),
        ]
    }

    #[test]
    fn node_reads_system_values_and_takes_the_shown_rows() {
        let mut at = CGPoint::new(-10., 20.5);
        let mut size = CGSize::new(300., 40.);
        let app = |pid| unsafe { AXUIElement::new_application(pid) };
        let list =
            |of: &[Element]| CFRetained::<CFType>::from(&*CFArray::from_retained_objects(of));
        let (at, size) = unsafe {
            (
                AXValue::new(AXValueType::CGPoint, NonNull::from(&mut at).cast()),
                AXValue::new(AXValueType::CGSize, NonNull::from(&mut size).cast()),
            )
        };
        let node = node([
            Some((&*CFString::from_static_str("AXTable")).into()),
            None,
            at.map(|v| (&*v).into()),
            size.map(|v| (&*v).into()),
            Some(list(&[app(1), app(2), app(3)])),
            Some(list(&[app(2)])),
            Some(list(&[])),
        ]);
        assert_eq!((node.role.as_str(), node.subrole.as_str()), ("AXTable", ""));
        assert_eq!(node.r, rect(-10., 20.5, 300., 40.));
        assert!(node.kids == [app(2)]);
    }

    #[test]
    fn walk_cuts_names_and_places_blocks() {
        assert_eq!(
            walked(&page(), |_| true),
            [
                (Kind::Group, rect(100., 30., 350., 300.)),
                (Kind::Body, rect(100., 60., 350., 200.)),
                (Kind::Control, rect(110., 280., 60., 24.)),
                (Kind::Paragraph, rect(114., 80., 212., 40.)),
                (Kind::Image, rect(420., 240., 30., 20.)),
                (Kind::Line, rect(114., 80., 212., 20.)),
            ]
        );
    }

    #[test]
    fn walk_goes_on_past_elements_that_do_not_answer() {
        let kinds: Vec<Kind> = walked(&page(), |i| i != 2).iter().map(|b| b.0).collect();
        assert_eq!(kinds, [Kind::Group, Kind::Control]);
    }

    #[test]
    fn walk_ends_on_a_tree_that_contains_itself() {
        let r = rect(100., 50., 100., 100.);
        let tree = [n("AXWindow", r, &[1]), n("AXList", r, &[1, 1])];
        assert_eq!(walked(&tree, |_| true).len(), MANY);
    }

    #[test]
    fn walk_reads_nothing_once_the_time_is_up() {
        let out = blocks(&[], rect(0., 0., 10., 10.), Instant::now());
        assert!(out.is_empty());
        let r = rect(0., 0., 100., 100.);
        let w = Window {
            id: 1,
            pid: 1,
            app: String::new(),
            r,
            z: 1,
            layer: 0,
            radius: 0.,
        };
        let root = n("AXWindow", r, &[1]);
        let out = walk(vec![(&w, root)], r, Instant::now(), |_: &usize| {
            panic!("read after the end")
        });
        assert!(out.is_empty());
    }
}
