//! 16px line icons. Most paths are Lucide's, some of them shortened or changed;
//! its licence is in `Resources/lucide-license.txt`.

use std::borrow::Cow;

use gpui::{px, svg, AssetSource, Result, SharedString, Styled, Svg};

use crate::theme::c;

macro_rules! icons {
    ($($name:ident $body:expr;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Icon { $($name),* }

        impl Icon {
            fn path(self) -> &'static str {
                match self { $(Icon::$name => concat!("icons/", stringify!($name), ".svg")),* }
            }

            fn body(path: &str) -> Option<&'static str> {
                match path {
                    $(concat!("icons/", stringify!($name), ".svg") => Some($body),)*
                    _ => None,
                }
            }
        }
    };
}

icons! {
    Image r#"<rect width="18" height="18" x="3" y="3" rx="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.1-3.1a2 2 0 0 0-2.8 0L6 21"/>"#;
    Text r#"<path d="M3 7V5a2 2 0 0 1 2-2h2M17 3h2a2 2 0 0 1 2 2v2M21 17v2a2 2 0 0 1-2 2h-2M7 21H5a2 2 0 0 1-2-2v-2M7 8h8M7 12h10M7 16h6"/>"#;
    Record r##"<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="3.5" fill="#000" stroke="none"/>"##;
    Scroll r#"<path d="M3 2h18M3 22h18"/><rect width="18" height="12" x="3" y="6" rx="2"/>"#;
    Color r#"<path d="m12 9-8.4 8.4a2 2 0 0 0-.6 1.4V21h2.2a2 2 0 0 0 1.4-.6L15 12M18 9l.4.4a1 1 0 1 1-3 3l-3.8-3.8a1 1 0 1 1 3-3l.4.4 3.4-3.4a1 1 0 1 1 3 3z"/>"#;
    Pick r#"<path d="M4 4.7a.5.5 0 0 1 .7-.7l16 6.5a.5.5 0 0 1-.1 1l-6.1 1.5a2 2 0 0 0-1.4 1.5L11.5 20.6a.5.5 0 0 1-1 .1z"/>"#;
    Hand r#"<path d="M18 11V6a2 2 0 0 0-4 0M14 10V4a2 2 0 0 0-4 0v2M10 10.5V6a2 2 0 0 0-4 0v8M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.9-6-2.3l-3.6-3.6a2 2 0 0 1 2.8-2.8L7 15"/>"#;
    Rect r#"<rect width="18" height="14" x="3" y="5" rx="2"/>"#;
    Round r#"<path d="M4 20v-8a8 8 0 0 1 8-8h8"/>"#;
    Square r#"<path stroke-linejoin="miter" d="M4 20V4h16"/>"#;
    Half r##"<rect width="18" height="14" x="3" y="5" rx="2" fill="#000" fill-opacity=".4"/>"##;
    Full r##"<rect width="18" height="14" x="3" y="5" rx="2" fill="#000"/>"##;
    Unlined r#"<rect width="18" height="14" x="3" y="5" rx="2" stroke-dasharray="2 4.4"/>"#;
    Bubble r#"<path d="M21 14a2 2 0 0 1-2 2h-7l-5 5v-5H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2zM8 7.5h8M12 7.5V12"/>"#;
    Boxed r#"<rect width="18" height="16" x="3" y="4" rx="2"/><path d="M8 9h8M12 9v7"/>"#;
    Oval r#"<ellipse cx="12" cy="12" rx="9" ry="7"/>"#;
    Arrow r#"<path d="M11 5h8v8M19 5 5 19"/>"#;
    Pen r#"<path d="M3 17c3-8 6-12 8-10s-5 9-2 10 5-6 8-5 1 5 4 4"/>"#;
    Type r#"<path d="M12 4v16M4 7V5a1 1 0 0 1 1-1h14a1 1 0 0 1 1 1v2M9 20h6"/>"#;
    Number r#"<circle cx="12" cy="12" r="9"/><path d="m10 9.5 2.5-1.5v8"/>"#;
    Pointed r#"<circle cx="8" cy="12" r="6"/><path d="m7 10.6 1.6-1v5M14 12h8M19 9l3 3-3 3"/>"#;
    Mark r#"<path d="m9 11-6 6v3h9l3-3"/><path d="m22 12-4.6 4.6a2 2 0 0 1-2.8 0l-5.2-5.2a2 2 0 0 1 0-2.8L14 4"/>"#;
    Spot r#"<circle cx="12" cy="12" r="4"/><path d="M3 7V5a2 2 0 0 1 2-2h2M17 3h2a2 2 0 0 1 2 2v2M21 17v2a2 2 0 0 1-2 2h-2M7 21H5a2 2 0 0 1-2-2v-2"/>"#;
    Blur r#"<path d="M12 22a7 7 0 0 0 7-7c0-2-1-3.9-3-5.5s-3.5-4-4-6.5c-.5 2.5-2 4.9-4 6.5S5 13 5 15a7 7 0 0 0 7 7z"/>"#;
    Rule r#"<path d="M21.3 15.3a2.4 2.4 0 0 1 0 3.4l-2.6 2.6a2.4 2.4 0 0 1-3.4 0L2.7 8.7a2.4 2.4 0 0 1 0-3.4l2.6-2.6a2.4 2.4 0 0 1 3.4 0zM14.5 12.5l2-2M11.5 9.5l2-2M8.5 6.5l2-2M17.5 15.5l2-2"/>"#;
    Backdrop r#"<rect width="18" height="18" x="3" y="3" rx="2"/><rect width="10" height="8" x="7" y="8" rx="1"/>"#;
    Crop r#"<path d="M6 2v14a2 2 0 0 0 2 2h14M18 22V8a2 2 0 0 0-2-2H2"/>"#;
    Undo r#"<path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11"/>"#;
    Redo r#"<path d="m15 14 5-5-5-5"/><path d="M20 9H9.5a5.5 5.5 0 0 0 0 11H13"/>"#;
    Pin r#"<path d="M12 17v5M9 10.8a2 2 0 0 1-1.1 1.8l-1.8.9A2 2 0 0 0 5 15.2V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.8a2 2 0 0 0-1.1-1.8l-1.8-.9A2 2 0 0 1 15 10.8V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>"#;
    Save r#"<path d="M12 15V3M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5"/>"#;
    Copy r#"<rect width="14" height="14" x="8" y="8" rx="2"/><path d="M4 16a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2"/>"#;
    Edit r#"<path d="M21.2 6.8a1 1 0 0 0-4-4L3.8 16.2a2 2 0 0 0-.5.8L2 21.4a.5.5 0 0 0 .6.6l4.4-1.3a2 2 0 0 0 .8-.5zM15 5l4 4"/>"#;
    Timer r#"<path d="M10 2h4M12 14l3-3"/><circle cx="12" cy="14" r="8"/>"#;
    Again r#"<path d="M21 12a9 9 0 1 1-9-9c2.5 0 4.9 1 6.7 2.7L21 8M21 3v5h-5"/>"#;
    Tune r#"<path d="M14 17H5M19 7h-9"/><circle cx="17" cy="17" r="3"/><circle cx="7" cy="7" r="3"/>"#;
    Key r#"<rect width="20" height="14" x="2" y="5" rx="2"/><path d="M6 9h.01M10 9h.01M14 9h.01M18 9h.01M7 15h10"/>"#;
    Lock r#"<rect width="16" height="11" x="4" y="11" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/>"#;
    Find r#"<path d="m21 21-4.3-4.3"/><circle cx="11" cy="11" r="8"/>"#;
    Sound r#"<path d="M11 5 6.5 8.5H3v7h3.5L11 19zM16 9a5 5 0 0 1 0 6M19.4 18.4a9 9 0 0 0 0-12.8"/>"#;
    Mic r#"<path d="M12 19v3M19 10v2a7 7 0 0 1-14 0v-2"/><rect x="9" y="2" width="6" height="13" rx="3"/>"#;
    Trash r#"<path d="M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>"#;
    Less r#"<path d="M5 12h14"/>"#;
    More r#"<path d="M5 12h14M12 5v14"/>"#;
    Close r#"<path d="M18 6 6 18M6 6l12 12"/>"#;
    Check r#"<path d="M20 6 9 17l-5-5"/>"#;
    Alert r#"<circle cx="12" cy="12" r="9"/><path d="M12 8v5M12 16.5v.01"/>"#;
    Play r##"<path fill="#000" d="M7 4.5v15l12-7.5z"/>"##;
    Pause r#"<path stroke-width="4" d="M8 6v12M16 6v12"/>"#;
    Power r#"<path d="M12 2v10M18.4 6.6a9 9 0 1 1-12.8 0"/>"#;
    // The app's own mark: a window between crop marks.
    App r#"<path d="M2.5 7.5V6a3 3 0 0 1 3-3h2M16.5 3h2a3 3 0 0 1 3 3v1.5M21.5 16.5V18a3 3 0 0 1-3 3h-2M7.5 21h-2a3 3 0 0 1-3-3v-1.5"/><rect width="10" height="8" x="7" y="8" rx="2"/>"#;
}

/// A 16px icon. GPUI does not hand the text color down to an icon, so it is
/// always given.
pub fn icon(i: Icon, color: u32) -> Svg {
    svg()
        .path(i.path())
        .size(px(16.))
        .flex_none()
        .text_color(c(color))
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(Icon::body(path).map(|body| {
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"##
            )
            .into_bytes()
            .into()
        }))
    }

    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}
