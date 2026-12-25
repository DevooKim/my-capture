//! Between CoreGraphics pictures, our pixels, and files.

use std::path::Path;

use objc2_core_foundation::{
    CFData, CFDictionary, CFMutableData, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
    CGSize,
};
use objc2_core_graphics::{
    kCGColorSpaceSRGB, CGBitmapContextCreate, CGBitmapContextCreateImage, CGBitmapContextGetData,
    CGBitmapInfo, CGColor, CGColorRenderingIntent, CGColorSpace, CGContext, CGDataProvider,
    CGImage, CGImageAlphaInfo, CGImageByteOrderInfo, CGInterpolationQuality,
};
use objc2_image_io::{
    kCGImageDestinationLossyCompressionQuality, CGImageDestination, CGImageSource,
};

use super::screen::Shot;
use crate::bitmap::{Bitmap, Pix};

/// BGRA in memory with the alpha multiplied in, the one layout CoreGraphics
/// draws into. Opaque pictures are the same either way.
fn layout() -> CGBitmapInfo {
    CGBitmapInfo(CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0)
}

fn srgb() -> Option<CFRetained<CGColorSpace>> {
    CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
}

/// A canvas in sRGB with its origin at the top left, `k` pixels per unit.
pub(crate) struct Canvas {
    pub cx: CFRetained<CGContext>,
    w: u32,
    h: u32,
}

impl Canvas {
    pub fn new(w: u32, h: u32, k: f64) -> Result<Canvas, String> {
        let cx = unsafe {
            CGBitmapContextCreate(
                std::ptr::null_mut(),
                w as usize,
                h as usize,
                8,
                w as usize * 4,
                srgb().as_deref(),
                layout().0,
            )
        }
        .ok_or_else(|| format!("no canvas for {w}x{h}"))?;
        CGContext::translate_ctm(Some(&cx), 0., h as f64);
        CGContext::scale_ctm(Some(&cx), k, -k);
        Ok(Canvas { cx, w, h })
    }

    /// Draws an image upright into `r`.
    pub fn image(&self, image: &CGImage, r: CGRect) {
        let c = Some(&*self.cx);
        CGContext::save_g_state(c);
        CGContext::translate_ctm(c, r.origin.x, r.origin.y + r.size.height);
        CGContext::scale_ctm(c, 1., -1.);
        CGContext::draw_image(c, CGRect::new(CGPoint::ZERO, r.size), Some(image));
        CGContext::restore_g_state(c);
    }

    pub fn finish(self) -> Bitmap {
        CGContext::flush(Some(&self.cx));
        let at = CGBitmapContextGetData(Some(&self.cx));
        let len = self.w as usize * self.h as usize * 4;
        // The context owns `len` bytes there: rows are packed, see `new`.
        let mut data = unsafe { std::slice::from_raw_parts(at as *const u8, len) }.to_vec();
        straighten(&mut data);
        Bitmap {
            w: self.w,
            h: self.h,
            data,
        }
    }

    pub fn shot(self) -> Option<Shot> {
        CGBitmapContextCreateImage(Some(&self.cx)).map(Shot)
    }
}

fn from_data(w: usize, h: usize, data: &CFData) -> Option<CFRetained<CGImage>> {
    let provider = CGDataProvider::with_cf_data(Some(data))?;
    unsafe {
        CGImage::new(
            w,
            h,
            8,
            32,
            w * 4,
            srgb().as_deref(),
            layout(),
            Some(&provider),
            std::ptr::null(),
            true,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}

/// Divides the alpha back out.
fn straighten(data: &mut [u8]) {
    for p in data.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

/// Our pixels as a CoreGraphics image, in sRGB.
pub(crate) fn image(p: Pix) -> Result<CFRetained<CGImage>, String> {
    let mut data = p.data.to_vec();
    for px in data.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a != 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
    from_data(p.w as usize, p.h as usize, &CFData::from_bytes(&data))
        .ok_or_else(|| "picture could not be made".into())
}

impl Shot {
    /// Pixels as a picture, in sRGB.
    pub fn of(p: Pix) -> Result<Shot, String> {
        image(p).map(Shot)
    }

    pub fn size(&self) -> (u32, u32) {
        (
            CGImage::width(Some(&self.0)) as u32,
            CGImage::height(Some(&self.0)) as u32,
        )
    }

    /// The pixels exactly as the display shows them, for drawing the frozen
    /// screen back onto that display.
    pub fn native(&self) -> Result<Bitmap, String> {
        let (w, h) = self.size();
        let row = CGImage::bytes_per_row(Some(&self.0));
        let data = CGImage::data_provider(Some(&self.0))
            .and_then(|p| CGDataProvider::data(Some(&p)))
            .ok_or("the picture has no pixels")?;
        // Not modified while we read it: the image is immutable.
        let bytes = unsafe { data.as_bytes_unchecked() };
        let packed = w as usize * 4;
        if CGImage::bits_per_pixel(Some(&self.0)) != 32 || bytes.len() < row * h as usize {
            return self.srgb(0, 0, w, h);
        }
        let mut out = Vec::with_capacity(packed * h as usize);
        if row == packed {
            out.extend_from_slice(&bytes[..packed * h as usize]);
        } else {
            for y in 0..h as usize {
                out.extend_from_slice(&bytes[y * row..][..packed]);
            }
        }
        Ok(Bitmap { w, h, data: out })
    }

    /// A part of the picture, in pixels, converted to sRGB.
    pub fn srgb(&self, x: u32, y: u32, w: u32, h: u32) -> Result<Bitmap, String> {
        let part = CGImage::with_image_in_rect(
            Some(&self.0),
            CGRect::new(
                CGPoint::new(x as f64, y as f64),
                CGSize::new(w as f64, h as f64),
            ),
        )
        .ok_or("nothing there")?;
        let (w, h) = (CGImage::width(Some(&part)), CGImage::height(Some(&part)));
        let canvas = Canvas::new(w as u32, h as u32, 1.)?;
        CGContext::set_interpolation_quality(Some(&canvas.cx), CGInterpolationQuality::None);
        canvas.image(
            &part,
            CGRect::new(CGPoint::ZERO, CGSize::new(w as f64, h as f64)),
        );
        Ok(canvas.finish())
    }

    /// The same picture with a window's shadow around it, `room` points wide.
    pub fn with_shadow(&self, k: f32, room: f32) -> Result<Shot, String> {
        let (w, h) = self.size();
        let pad = (room * k).round();
        let canvas = Canvas::new(w + 2 * pad as u32, h + 2 * pad as u32, 1.)?;
        let k = k as f64;
        CGContext::set_shadow_with_color(
            Some(&canvas.cx),
            CGSize::new(0., -14. * k),
            30. * k,
            Some(&CGColor::new_srgb(0., 0., 0., 0.42)),
        );
        canvas.image(
            &self.0,
            CGRect::new(
                CGPoint::new(pad as f64, pad as f64),
                CGSize::new(w as f64, h as f64),
            ),
        );
        canvas.shot().ok_or_else(|| "no shadow".into())
    }
}

/// Scales to exactly `w` x `h`, for thumbnails and smaller copies.
pub fn resize(p: Pix, w: u32, h: u32) -> Result<Bitmap, String> {
    let canvas = Canvas::new(w.max(1), h.max(1), 1.)?;
    CGContext::set_interpolation_quality(Some(&canvas.cx), CGInterpolationQuality::High);
    canvas.image(
        &*image(p)?,
        CGRect::new(CGPoint::ZERO, CGSize::new(w.max(1) as f64, h.max(1) as f64)),
    );
    Ok(canvas.finish())
}

/// PNG, tagged sRGB, with `k` pixels per point so a Retina capture pastes at
/// its real size. Fast compression: a full 4K screen takes tens of ms.
pub fn png(p: Pix, k: f32) -> Result<Vec<u8>, String> {
    let opaque = p.data.chunks_exact(4).all(|px| px[3] == 255);
    let n = if opaque { 3 } else { 4 };
    let mut raw = vec![0; p.w as usize * p.h as usize * n];
    for (to, px) in raw.chunks_exact_mut(n).zip(p.data.chunks_exact(4)) {
        to[..3].copy_from_slice(&[px[2], px[1], px[0]]);
        if n == 4 {
            to[3] = px[3];
        }
    }
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, p.w, p.h);
    e.set_color(if opaque {
        png::ColorType::Rgb
    } else {
        png::ColorType::Rgba
    });
    e.set_compression(png::Compression::Fast);
    e.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let per_meter = (72. * k / 0.0254).round() as u32;
    e.set_pixel_dims(Some(png::PixelDimensions {
        xppu: per_meter,
        yppu: per_meter,
        unit: png::Unit::Meter,
    }));
    let mut writer = e.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&raw).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

/// JPEG at quality 0.9 on white.
pub fn jpeg(p: Pix) -> Result<Vec<u8>, String> {
    let canvas = Canvas::new(p.w, p.h, 1.)?;
    let all = CGRect::new(CGPoint::ZERO, CGSize::new(p.w as f64, p.h as f64));
    CGContext::set_rgb_fill_color(Some(&canvas.cx), 1., 1., 1., 1.);
    CGContext::fill_rect(Some(&canvas.cx), all);
    canvas.image(&*image(p)?, all);
    let shot = canvas.shot().ok_or("no picture")?;
    let data = CFMutableData::new(None, 0).ok_or("no memory")?;
    let quality = CFNumber::new_f64(0.9);
    unsafe {
        let options = CFDictionary::<CFString, CFType>::from_slices(
            &[kCGImageDestinationLossyCompressionQuality],
            &[&*quality],
        );
        let to = CGImageDestination::with_data(
            &data,
            &CFString::from_static_str("public.jpeg"),
            1,
            None,
        )
        .ok_or("no JPEG encoder")?;
        to.add_image(&shot.0, Some(options.as_opaque()));
        if !to.finalize() {
            return Err("JPEG failed".into());
        }
    }
    Ok(data.to_vec())
}

/// Reads any picture file into sRGB pixels.
pub fn open(path: &Path) -> Result<Bitmap, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let data = CFData::from_bytes(&bytes);
    let image =
        unsafe { CGImageSource::with_data(&data, None).and_then(|s| s.image_at_index(0, None)) }
            .ok_or_else(|| format!("not a picture: {}", path.display()))?;
    let shot = Shot(image);
    let (w, h) = shot.size();
    shot.srgb(0, 0, w, h)
}
