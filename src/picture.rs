//! Captured pixels on the GPU.

use std::sync::{Arc, OnceLock};

use gpui::{point, px, size, Bounds, Corners, Pixels, RenderImage, Window};
use image::{Frame, RgbaImage};
use mccore::bitmap::{Bitmap, Pix};

/// Metal takes textures up to 16384 px; taller pictures are cut into strips.
const STRIP: u32 = 8192;

/// A picture GPUI can draw and we can still read. Drawing needs BGRA with
/// straight alpha, which is what `Bitmap` holds, so nothing is converted.
pub struct Picture {
    pub w: u32,
    pub h: u32,
    strips: Vec<Arc<RenderImage>>,
    /// Only when there are several strips; one strip is read back directly.
    whole: Option<Bitmap>,
    half: OnceLock<Option<Box<Picture>>>,
}

fn upload(w: u32, h: u32, data: Vec<u8>) -> Arc<RenderImage> {
    let image = RgbaImage::from_raw(w, h, data).expect("a bitmap holds w * h * 4 bytes");
    Arc::new(RenderImage::new(vec![Frame::new(image)]))
}

impl Picture {
    pub fn new(b: Bitmap) -> Picture {
        let (w, h) = (b.w, b.h);
        let (strips, whole) = if h <= STRIP {
            (vec![upload(w, h, b.data)], None)
        } else {
            let strip = STRIP as usize * w as usize * 4;
            let cut = b.data.chunks(strip);
            let strips = cut.map(|d| upload(w, (d.len() / 4) as u32 / w, d.to_vec()));
            (strips.collect(), Some(b))
        };
        Picture {
            w,
            h,
            strips,
            whole,
            half: OnceLock::new(),
        }
    }

    pub fn pix(&self) -> Pix<'_> {
        match &self.whole {
            Some(b) => b.pix(),
            None => Pix::new(
                self.w,
                self.h,
                self.strips[0].as_bytes(0).unwrap_or_default(),
            ),
        }
    }

    /// Half the size, made when first needed: the GPU blends four neighbours
    /// only, so a picture shown below half size would lose thin lines.
    fn half(&self) -> Option<&Picture> {
        self.half
            .get_or_init(|| {
                (self.w > 256 && self.h > 256).then(|| Box::new(Picture::new(halve(self.pix()))))
            })
            .as_deref()
    }

    /// Draws the whole picture into `to`, rounded.
    pub fn paint(&self, to: Bounds<Pixels>, radius: Pixels, window: &mut Window) {
        let shown = f32::from(to.size.width) * window.scale_factor();
        if shown < self.w as f32 / 2. {
            if let Some(half) = self.half() {
                return half.paint(to, radius, window);
            }
        }
        let last = self.strips.len() - 1;
        let scale = f32::from(to.size.height) / self.h as f32;
        for (i, strip) in self.strips.iter().enumerate() {
            let rows = strip.size(0).height.0 as f32;
            let at = Bounds::new(
                point(
                    to.origin.x,
                    to.origin.y + px((i as u32 * STRIP) as f32 * scale),
                ),
                size(to.size.width, px(rows * scale)),
            );
            let zero = px(0.);
            let round = Corners {
                top_left: if i == 0 { radius } else { zero },
                top_right: if i == 0 { radius } else { zero },
                bottom_left: if i == last { radius } else { zero },
                bottom_right: if i == last { radius } else { zero },
            };
            if let Err(err) = window.paint_image(at, round, strip.clone(), 0, false) {
                eprintln!("[capture] picture {}x{}: {err}", self.w, self.h);
            }
        }
    }

    /// Frees the window's copy on the GPU. Needed only while the window stays.
    pub fn forget(&self, window: &mut Window) {
        for strip in &self.strips {
            let _ = window.drop_image(strip.clone());
        }
        if let Some(Some(half)) = self.half.get() {
            half.forget(window);
        }
    }
}

fn halve(p: Pix) -> Bitmap {
    let (w, h) = (p.w / 2, p.h / 2);
    let mut data = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        let (a, b) = (p.row(y * 2), p.row(y * 2 + 1));
        for (a, b) in a.chunks_exact(8).zip(b.chunks_exact(8)).take(w as usize) {
            let at = [&a[..4], &a[4..], &b[..4], &b[4..]];
            let alpha: u32 = at.iter().map(|c| c[3] as u32).sum();
            for i in 0..3 {
                let sum: u32 = at.iter().map(|c| c[i] as u32 * c[3] as u32).sum();
                data.push((sum / alpha.max(1)) as u8);
            }
            data.push((alpha / 4) as u8);
        }
    }
    Bitmap { w, h, data }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halving_does_not_darken_clear_corners() {
        let clear = [0u8, 0, 0, 0];
        let red = [0u8, 0, 200, 255];
        let data = [clear, red, red, red].concat();
        let half = halve(Pix::new(2, 2, &data));
        assert_eq!(half.data, [0, 0, 200, 191]);
        assert_eq!(halve(Pix::new(1, 1, &red)).data.len(), 0);
    }

    #[test]
    fn a_tall_picture_reads_back_whole() {
        let (w, h) = (3, STRIP + 10);
        let data: Vec<u8> = (0..w * h * 4).map(|i| (i / 7) as u8).collect();
        let p = Picture::new(Bitmap {
            w,
            h,
            data: data.clone(),
        });
        assert_eq!(p.strips.len(), 2);
        assert!(p.pix().data == data);
    }
}
