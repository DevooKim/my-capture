//! Colors as people write them.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    #[default]
    Hex,
    Rgb,
    Oklch,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Hex, Format::Rgb, Format::Oklch];

    pub fn label(self) -> &'static str {
        match self {
            Format::Hex => "HEX",
            Format::Rgb => "RGB",
            Format::Oklch => "OKLCH",
        }
    }

    /// `0xrrggbb` as CSS.
    pub fn write(self, c: u32) -> String {
        let [_, r, g, b] = c.to_be_bytes();
        match self {
            Format::Hex => format!("#{r:02X}{g:02X}{b:02X}"),
            Format::Rgb => format!("rgb({r} {g} {b})"),
            Format::Oklch => oklch(r, g, b),
        }
    }
}

fn oklch(r: u8, g: u8, b: u8) -> String {
    let [r, g, b] = [r, g, b].map(|v| {
        let v = v as f64 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    let lum = 0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s;
    let a = 1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s;
    let b = 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s;
    let chroma = a.hypot(b);
    let hue = if chroma < 0.002 {
        0.
    } else {
        b.atan2(a).to_degrees().rem_euclid(360.)
    };
    format!("oklch({lum:.3} {chroma:.3} {hue:.1})")
}

/// Black or white, whichever reads on `c`.
pub fn ink_on(c: u32) -> u32 {
    let [_, r, g, b] = c.to_be_bytes();
    if r as u32 * 299 + g as u32 * 587 + b as u32 * 114 > 165_000 {
        0x1b1b1b
    } else {
        0xffffff
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_css_colors() {
        assert_eq!(Format::Hex.write(0xd9573f), "#D9573F");
        assert_eq!(Format::Rgb.write(0xd9573f), "rgb(217 87 63)");
        assert_eq!(Format::Oklch.write(0xff0000), "oklch(0.628 0.258 29.2)");
        assert_eq!(Format::Oklch.write(0x808080), "oklch(0.600 0.000 0.0)");
        assert_eq!(Format::Oklch.write(0x000000), "oklch(0.000 0.000 0.0)");
    }

    #[test]
    fn ink_reads_on_every_annotation_color() {
        for (c, ink) in [
            (0xf0442e, 0xffffff),
            (0xffc53d, 0x1b1b1b),
            (0x2fb26b, 0xffffff),
            (0x2f7df6, 0xffffff),
            (0x1b1b1b, 0xffffff),
        ] {
            assert_eq!(ink_on(c), ink, "{c:06x}");
        }
    }
}
