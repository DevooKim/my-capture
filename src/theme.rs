//! Colors and sizes of the mockup (docs/design/index.html).

use gpui::{rgb, rgba, Hsla, Rgba};

pub const FG: u32 = 0xfafafa;
pub const MUTED: u32 = 0xa4a4a4;
pub const FAINT: u32 = 0x8a8a8a;
pub const BG: u32 = 0x141414;
/// Bars, menus, headers.
pub const POP: u32 = 0x1b1b1b;
/// Behind pictures.
pub const WELL: u32 = 0x0d0d0d;
pub const TIP: u32 = 0x262626;
pub const INK: u32 = 0xebebeb;
pub const INK_FG: u32 = 0x121212;
/// What is about to be captured.
pub const GUIDE: u32 = 0x35a7ee;
pub const GUIDE_FG: u32 = 0x04131d;
pub const REC: u32 = 0xff5145;
pub const BAD: u32 = 0xff8a80;

// White over the dark, alpha in the last byte.
pub const BORDER: u32 = 0xffffff1c;
pub const LINE: u32 = 0xffffff17;
pub const HOVER: u32 = 0xffffff12;
pub const FILL: u32 = 0xffffff17;
pub const ON: u32 = 0xffffff21;

pub const SMALL: f32 = 13.;
pub const BODY: f32 = 14.;
pub const RADIUS: f32 = 8.;
pub const RADIUS_POP: f32 = 14.;
pub const FONT: &str = ".SystemUIFont";

/// Annotation colors.
pub const INKS: [(u32, &str); 5] = [
    (0xf0442e, "빨강"),
    (0xffc53d, "노랑"),
    (0x2fb26b, "초록"),
    (0x2f7df6, "파랑"),
    (0x1b1b1b, "검정"),
];

/// Backdrop colors.
pub const BACKDROPS: [u32; 11] = [
    0xe9e4da, 0xcdd3c9, 0x8a9e8f, 0x35524a, 0x1f2a44, 0x8db4c9, 0xf2b84b, 0xd9573f, 0xc7694a,
    0x3b3a39, 0xffffff,
];

pub fn c(color: u32) -> Rgba {
    rgb(color)
}

/// With the alpha in the last byte.
pub fn ca(color: u32) -> Rgba {
    rgba(color)
}

pub fn alpha(color: u32, a: f32) -> Hsla {
    Hsla::from(rgb(color)).opacity(a)
}
