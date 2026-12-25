//! The finished picture, drawn with CoreGraphics.

use std::cell::RefCell;
use std::collections::HashMap;

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSColor, NSFont, NSFontAttributeName, NSFontWeightSemibold, NSForegroundColorAttributeName,
    NSGraphicsContext, NSStringDrawing,
};
use objc2_core_foundation::CGSize;
use objc2_core_graphics::{
    CGBlendMode, CGColor, CGContext, CGInterpolationQuality, CGLineCap, CGLineJoin,
};
use objc2_foundation::{NSDictionary, NSPoint, NSString};

use super::picture::{image, Canvas};
use super::screen::to_cg;
use crate::bitmap::{Bitmap, Pix};
use crate::doc::{round_rect, Doc, Form, Op, Seg, Shape, Tool, SPOT, TINT};
use crate::geom::{rect, Rect};
use crate::patch;

/// How dark a spotlight makes the rest.
pub const DIM: f32 = 0.58;

type Style = Retained<NSDictionary<NSString, AnyObject>>;

fn style(size: f32, color: u32) -> Style {
    let font = NSFont::systemFontOfSize_weight(size as f64, unsafe { NSFontWeightSemibold });
    let [_, r, g, b] = color.to_be_bytes().map(|v| v as f64 / 255.);
    let color = NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.);
    let (font, color): (&AnyObject, &AnyObject) = (&font, &color);
    let names = unsafe { [NSFontAttributeName, NSForegroundColorAttributeName] };
    NSDictionary::from_slices(&names, &[font, color])
}

/// Width of semibold system text. Remembered: labels are measured on every
/// frame while they are dragged.
pub fn text_width(text: &str, size: f32) -> f32 {
    thread_local!(static SEEN: RefCell<HashMap<(String, u32), f32>> = RefCell::default());
    SEEN.with_borrow_mut(|seen| {
        *seen
            .entry((text.to_string(), size.to_bits()))
            .or_insert_with(|| {
                autoreleasepool(|_| unsafe {
                    NSString::from_str(text)
                        .sizeWithAttributes(Some(&style(size, 0)))
                        .width as f32
                })
            })
    })
}

fn trace(cx: &CGContext, segs: &[Seg]) {
    let c = Some(cx);
    CGContext::begin_path(c);
    for s in segs {
        match *s {
            Seg::Move(p) => CGContext::move_to_point(c, p.x as f64, p.y as f64),
            Seg::Line(p) => CGContext::add_line_to_point(c, p.x as f64, p.y as f64),
            Seg::Quad(p, a) => CGContext::add_quad_curve_to_point(
                c, a.x as f64, a.y as f64, p.x as f64, p.y as f64,
            ),
            Seg::Cubic(p, a, b) => CGContext::add_curve_to_point(
                c, a.x as f64, a.y as f64, b.x as f64, b.y as f64, p.x as f64, p.y as f64,
            ),
            Seg::Close => CGContext::close_path(c),
        }
    }
}

fn fill(cx: &CGContext, color: u32, alpha: f32) {
    let [_, r, g, b] = color.to_be_bytes().map(|v| v as f64 / 255.);
    CGContext::set_fill_color_with_color(Some(cx), Some(&CGColor::new_srgb(r, g, b, alpha as f64)));
}

fn paint(cx: &CGContext, op: &Op) {
    let c = Some(cx);
    match op {
        Op::Fill(segs, color) | Op::Tint(segs, color) => {
            fill(
                cx,
                *color,
                if matches!(op, Op::Tint(..)) { TINT } else { 1. },
            );
            trace(cx, segs);
            CGContext::fill_path(c);
        }
        Op::Stroke(segs, width, color) => {
            let [_, r, g, b] = color.to_be_bytes().map(|v| v as f64 / 255.);
            CGContext::set_stroke_color_with_color(c, Some(&CGColor::new_srgb(r, g, b, 1.)));
            CGContext::set_line_width(c, *width as f64);
            CGContext::set_line_cap(c, CGLineCap::Round);
            CGContext::set_line_join(c, CGLineJoin::Round);
            trace(cx, segs);
            CGContext::stroke_path(c);
        }
        Op::Text {
            at,
            center,
            size,
            text,
            color,
        } => autoreleasepool(|_| unsafe {
            let (text, style) = (NSString::from_str(text), style(*size, *color));
            let area = text.sizeWithAttributes(Some(&style));
            let x = at.x as f64 - if *center { area.width / 2. } else { 0. };
            NSGraphicsContext::saveGraphicsState_class();
            NSGraphicsContext::setCurrentContext(Some(
                &NSGraphicsContext::graphicsContextWithCGContext_flipped(cx, true),
            ));
            text.drawAtPoint_withAttributes(
                NSPoint::new(x, at.y as f64 - area.height / 2.),
                Some(&style),
            );
            NSGraphicsContext::restoreGraphicsState_class();
        }),
    }
}

/// Shapes on nothing, `k` pixels per point.
pub fn sketch(ops: &[Op], w: u32, h: u32, k: f32) -> Result<Bitmap, String> {
    let canvas = Canvas::new(w, h, k as f64)?;
    for op in ops {
        paint(&canvas.cx, op);
    }
    Ok(canvas.finish())
}

/// The pixels an area of the picture covers, at least one.
pub fn pixels(r: Rect, k: f32, p: Pix) -> (u32, u32, u32, u32) {
    let r = r
        .scale(k)
        .round_out()
        .intersect(rect(0., 0., p.w as f32, p.h as f32));
    (r.x as u32, r.y as u32, r.w as u32, r.h as u32)
}

/// What a highlighter or a blur puts over the area `r` of the picture.
pub fn cover(p: Pix, k: f32, r: Rect, s: &Shape) -> Bitmap {
    let (x, y, w, h) = pixels(r, k, p);
    let part = p.crop(x, y, w, h);
    if s.tool == Tool::Mark {
        patch::dye(part.pix(), s.color)
    } else {
        patch::blur(part.pix(), (1.5 + 0.45 * s.size) * k, s.seed)
    }
}

/// Draws the capture with everything done to it. `k` is the picture's pixels
/// per point, `out` the result's; `radius` rounds the corners of a window.
pub fn compose(p: Pix, k: f32, radius: f32, doc: &Doc, out: f32) -> Result<Bitmap, String> {
    let (w, h) = doc.size();
    let size = |v: f32| (v * out).round().max(1.) as u32;
    let canvas = Canvas::new(size(w), size(h), out as f64)?;
    let cx = &*canvas.cx;
    let c = Some(cx);
    CGContext::set_interpolation_quality(c, CGInterpolationQuality::High);
    let (crop, pad) = (doc.crop, doc.pad());
    let frame = rect(pad, pad, crop.w, crop.h);
    let whole = crop.w * k >= p.w as f32 - 1. && crop.h * k >= p.h as f32 - 1.;
    let round = match doc.backdrop {
        Some(b) => b.round,
        None if whole => radius,
        None => 0.,
    };
    if let Some(b) = doc.backdrop {
        fill(cx, b.color, 1.);
        CGContext::fill_rect(c, to_cg(rect(0., 0., w, h)));
        if b.shade > 0. {
            CGContext::save_g_state(c);
            CGContext::set_shadow_with_color(
                c,
                // The context is flipped but shadows are not.
                CGSize::new(0., -(b.pad * 0.25 * out) as f64),
                (b.pad * out) as f64,
                Some(&CGColor::new_srgb(0., 0., 0., shadow(b.shade) as f64)),
            );
            fill(cx, 0x888888, 1.);
            trace(cx, &round_rect(frame, round));
            CGContext::fill_path(c);
            CGContext::restore_g_state(c);
        }
    }
    if round > 0. {
        trace(cx, &round_rect(frame, round));
        CGContext::clip(c);
    } else {
        CGContext::clip_to_rect(c, to_cg(frame));
    }
    CGContext::translate_ctm(c, (pad - crop.x) as f64, (pad - crop.y) as f64);
    let full = rect(0., 0., p.w as f32 / k, p.h as f32 / k);
    canvas.image(&*image(p)?, to_cg(full));
    for s in &doc.shapes {
        if let (Form::Box(r), Tool::Mark | Tool::Blur) = (&s.form, s.tool) {
            let r = r.intersect(full);
            if r.is_empty() {
                continue;
            }
            let part = cover(p, k, r, s);
            CGContext::save_g_state(c);
            trace(
                cx,
                &round_rect(r, if s.tool == Tool::Mark { 4. } else { 0. }),
            );
            CGContext::clip(c);
            let (x, y, w, h) = pixels(r, k, p);
            let at = rect(x as f32, y as f32, w as f32, h as f32).scale(1. / k);
            canvas.image(&*image(part.pix())?, to_cg(at));
            CGContext::restore_g_state(c);
        }
    }
    if doc.boxes(Tool::Spot).next().is_some() {
        unsafe { CGContext::begin_transparency_layer(c, None) };
        fill(cx, 0, DIM);
        CGContext::fill_rect(c, to_cg(crop));
        CGContext::set_blend_mode(c, CGBlendMode::Clear);
        for r in doc.boxes(Tool::Spot) {
            trace(cx, &round_rect(r, SPOT));
            CGContext::fill_path(c);
        }
        CGContext::end_transparency_layer(c);
        CGContext::set_blend_mode(c, CGBlendMode::Normal);
    }
    for op in doc.shapes.iter().flat_map(|s| s.ops()) {
        paint(cx, &op);
    }
    Ok(canvas.finish())
}

/// Opacity of a backdrop's shadow for its 0 to 100 setting.
pub fn shadow(shade: f32) -> f32 {
    shade / 170.
}
