//! Text recognition with Vision.

use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Condvar, Mutex, Once};

use crate::bitmap::{Bitmap, Pix};
use crate::geom::{rect, Rect};
use crate::text::{arrange, Line, Word};
use objc2::rc::{autoreleasepool, Retained};
use objc2::{msg_send, AnyThread};
use objc2_core_foundation::{CFRetained, CGRect};
use objc2_core_graphics::{
    kCGColorSpaceSRGB, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage,
    CGImageAlphaInfo, CGImageByteOrderInfo,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSRange, NSString};
use objc2_vision::{
    VNDetectBarcodesRequest, VNImageRequestHandler, VNRecognizeTextRequest, VNRecognizedText,
    VNRectangleObservation, VNRequest,
};

type Job = Box<dyn FnOnce() + Send>;

/// What somebody waits for, and what can come after that.
static JOBS: Mutex<[VecDeque<Job>; 2]> = Mutex::new([VecDeque::new(), VecDeque::new()]);
static NEWS: Condvar = Condvar::new();

/// Runs `job` on the one thread that reads text; `now` puts it before those
/// nobody waits for. While macOS prepares its model a reading takes half a
/// minute, and each one that waits for it holds two threads of the pool the
/// rest of the app works on: thirty pictures would stop everything.
pub async fn in_turn<T: Send + 'static>(
    now: bool,
    job: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    static START: Once = Once::new();
    START.call_once(|| {
        std::thread::spawn(|| loop {
            let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
            let next = loop {
                match jobs.iter_mut().find_map(VecDeque::pop_front) {
                    Some(job) => break job,
                    None => jobs = NEWS.wait(jobs).unwrap_or_else(|e| e.into_inner()),
                }
            };
            drop(jobs);
            // The thread outlives a job that fails.
            let _ = catch_unwind(AssertUnwindSafe(next));
        });
    });
    let (tx, rx) = async_channel::bounded(1);
    JOBS.lock().unwrap_or_else(|e| e.into_inner())[usize::from(!now)].push_back(Box::new(
        move || {
            let _ = tx.try_send(job());
        },
    ));
    NEWS.notify_one();
    rx.recv()
        .await
        .map_err(|_| "text recognition stopped".into())
}

/// Loads the recognition model so the first real use is fast. Called once on a background thread at launch.
pub fn warm_up() {
    // The letters HI: Vision loads the second half of a model when it first meets text, and Latin text brings in both models.
    let (w, h) = (96, 56);
    let mut data = vec![255; w * h * 4];
    for (i, px) in data.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i % w, i / w);
        let stem = matches!(x, 20..=24 | 40..=44 | 60..=64) && (12..=44).contains(&y);
        if stem || (20..=44).contains(&x) && (26..=30).contains(&y) {
            px[..3].fill(0);
        }
    }
    let _ = read(Pix::new(w as u32, h as u32, &data), 2.);
}

/// Text in the picture, in points from its top left (`k` pixels per point), arranged.
pub fn read(p: Pix, k: f32) -> Result<Vec<Line>, String> {
    if p.w < 8 || p.h < 8 {
        return Ok(Vec::new());
    }
    // Vision finds nothing in a strip much longer than it is wide, so a thin one is made higher and a tall one is read in bands.
    if p.w > 30 * p.h {
        let mut data = p.data.to_vec();
        let size = p.w as usize * p.w.div_ceil(6) as usize * 4;
        data.extend(p.at(0, p.h - 1).into_iter().cycle().take(size - data.len()));
        let (w, h) = (p.w, p.w.div_ceil(6));
        return read(Bitmap { w, h, data }.pix(), k);
    }
    let band = ((2000. * k) as u32).min(6 * p.w);
    // Room for the tallest line, so that each one is whole in some band.
    let shared = ((100. * k) as u32).min(band / 2);
    let mut found: Vec<Line> = Vec::new();
    let mut top = 0;
    loop {
        let h = band.min(p.h - top);
        let last = top + h == p.h;
        let before = found.len();
        let n = p.w as usize * 4;
        let part = Pix::new(p.w, h, &p.data[top as usize * n..][..h as usize * n]);
        for mut piece in autoreleasepool(|_| pieces(part))? {
            let r = piece.r;
            let cut = top > 0 && r.y < 2. * k || !last && r.bottom() > (h - shared / 4) as f32;
            let r = r.shift(0., top as f32);
            if cut || found[..before].iter().rev().any(|f| same(f.r, r)) {
                continue;
            }
            piece.r = r;
            for w in &mut piece.words {
                w.r = w.r.shift(0., top as f32);
            }
            found.push(piece);
        }
        if last {
            break;
        }
        top += h - shared;
    }
    for l in &mut found {
        l.r = l.r.scale(1. / k);
        for w in &mut l.words {
            w.r = w.r.scale(1. / k);
        }
    }
    Ok(arrange(found))
}

/// Whether two pieces are readings of the same line.
fn same(a: Rect, b: Rect) -> bool {
    let i = a.intersect(b);
    i.w > 0. && i.h > a.h.min(b.h) / 2.
}

/// The recognized pieces of a picture Vision can take in at once, in pixels.
fn pieces(p: Pix) -> Result<Vec<Line>, String> {
    let image = image(p).ok_or("no image for text recognition")?;
    let handler = unsafe {
        VNImageRequestHandler::initWithCGImage_options(
            VNImageRequestHandler::alloc(),
            &image,
            &NSDictionary::new(),
        )
    };
    let run = |languages: &[&str], correct: bool| {
        let request = VNRecognizeTextRequest::new();
        let languages: Vec<_> = languages.iter().map(|l| NSString::from_str(l)).collect();
        request.setRecognitionLanguages(&NSArray::from_retained_slice(&languages));
        request.setUsesLanguageCorrection(correct);
        // Guessing the language reads short Korean words as Latin letters.
        request.setAutomaticallyDetectsLanguage(false);
        handler
            .performRequests_error(&NSArray::from_slice(&[&request as &VNRequest]))
            .map_err(|e| format!("text recognition: {}", e.localizedDescription()))?;
        Ok::<_, String>(lines(&request, p))
    };
    let mut found = run(&["ko-KR", "en-US"], true)?;
    // The Korean model confuses letters in English and code (c and C, l and I), so lines without Korean are read again by the Latin one.
    if found.iter().any(latin) {
        for l in run(&["en-US"], false)? {
            // Its own habit is to see the i of iPhone as an inverted exclamation mark.
            if l.words.iter().any(|w| w.s.contains('¡')) {
                continue;
            }
            let area = |f: &Line| f.r.intersect(l.r).area() / f.r.area().max(l.r.area());
            if let Some(f) = found.iter_mut().find(|f| latin(f) && area(f) > 0.8) {
                *f = l;
            }
        }
    }
    for mut code in codes(&handler, p) {
        // What the text model makes of the squares is noise.
        found.retain(|l| !code.r.contains(l.r.center()));
        // As high as a line of text, or everything beside the code would be
        // taken for cells of the same row.
        let r = code.r.grow(0., code.r.h * -0.45);
        code.r = r;
        code.words[0].r = r;
        found.push(code);
    }
    Ok(found)
}

/// QR and bar codes as lines that say what is in them.
fn codes(handler: &VNImageRequestHandler, p: Pix) -> Vec<Line> {
    let request = unsafe { VNDetectBarcodesRequest::new() };
    if let Err(err) = handler.performRequests_error(&NSArray::from_slice(&[&request as &VNRequest]))
    {
        eprintln!("[capture] codes: {}", err.localizedDescription());
        return Vec::new();
    }
    let found = unsafe { request.results() };
    found
        .iter()
        .flatten()
        .filter_map(|o| {
            let s = unsafe { o.payloadStringValue() }?.to_string();
            let r = place(unsafe { o.boundingBox() }, p);
            let words = vec![Word { r, s }];
            Some(Line { r, words, para: 0 })
        })
        .collect()
}

/// Whether the line has letters, all of them Latin.
fn latin(l: &Line) -> bool {
    let mut letters = l
        .words
        .iter()
        .flat_map(|w| w.s.chars())
        .filter(|c| c.is_alphabetic());
    letters.next().is_some_and(|c| c < '\u{250}') && letters.all(|c| c < '\u{250}')
}

fn lines(request: &VNRecognizeTextRequest, p: Pix) -> Vec<Line> {
    let found = request.results();
    let best = found
        .iter()
        .flatten()
        .filter_map(|o| o.topCandidates(1).firstObject());
    best.filter_map(|t| line(&t, p)).collect()
}

/// One reading with the boxes of its words.
fn line(t: &VNRecognizedText, p: Pix) -> Option<Line> {
    let text = t.string().to_string();
    // The round buttons of a window are read as a bullet.
    if text == "•" && t.confidence() < 0.5 {
        return None;
    }
    let mut at = 0;
    let mut words = Vec::new();
    for w in text.split(' ') {
        let n = w.encode_utf16().count();
        if n > 0 {
            let range = NSRange::new(at, n);
            let b: Result<Retained<VNRectangleObservation>, Retained<NSError>> =
                unsafe { msg_send![t, boundingBoxForRange: range, error: _] };
            let r = place(unsafe { b.ok()?.boundingBox() }, p);
            words.push(Word { r, s: w.into() });
        }
        at += n + 1;
    }
    let r = words.iter().map(|w| w.r).reduce(Rect::union)?;
    Some(Line { r, words, para: 0 })
}

/// Vision counts from 0 to 1, from the bottom.
fn place(b: CGRect, p: Pix) -> Rect {
    let (w, h) = (p.w as f64, p.h as f64);
    rect(
        (b.origin.x * w) as f32,
        ((1. - b.origin.y - b.size.height) * h) as f32,
        (b.size.width * w) as f32,
        (b.size.height * h) as f32,
    )
}

/// The pixels as an image. They are not copied, so it must not outlive them.
fn image(p: Pix) -> Option<CFRetained<CGImage>> {
    let info = CGImageAlphaInfo::NoneSkipFirst.0 | CGImageByteOrderInfo::Order32Little.0;
    unsafe {
        let bytes = p.data.as_ptr().cast();
        let data = CGDataProvider::with_data(std::ptr::null_mut(), bytes, p.data.len(), None)?;
        let space = CGColorSpace::with_name(Some(kCGColorSpaceSRGB))?;
        CGImage::new(
            p.w as usize,
            p.h as usize,
            8,
            32,
            p.w as usize * 4,
            Some(&space),
            CGBitmapInfo(info),
            Some(&data),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}
