//! Reads, plays and rewrites the recorded MP4 files.

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, Bool};
use objc2::{AnyThread, MainThreadMarker, Message};
use objc2_av_foundation::*;
use objc2_core_foundation::CFRetained;
use objc2_core_media::{kCMTimeZero, CMFormatDescription, CMSampleBuffer, CMTime, CMTimeRange};
use objc2_core_video::*;
use objc2_foundation::{ns_string, NSArray, NSDictionary, NSNumber, NSString, NSURL};
use objc2_quartz_core::CACurrentMediaTime;

use crate::bitmap::{Bitmap, Pix};
use crate::gif;

/// Two moments closer than this are the same one.
const EPS: f64 = 1e-4;

/// The facts about a movie file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Info {
    pub w: u32,
    pub h: u32,
    pub secs: f64,
    /// Whether it has a sound track.
    pub sound: bool,
}

/// Size, length and sound of a movie; an error when it cannot be played.
pub fn info(path: &Path) -> Result<Info, String> {
    let c = Clip::open(path)?;
    Ok(Info {
        w: c.w,
        h: c.h,
        secs: c.secs,
        sound: !c.audio.is_empty(),
    })
}

/// Whether the hardware H.264 encoder takes pictures of this size, and players
/// elsewhere the result.
pub(super) fn fits_h264(w: u32, h: u32) -> bool {
    w <= 4096 && h <= 4096 && w * h <= 4096 * 2304
}

/// Frames nearest to the given seconds, scaled down to fit `max` pixels; for
/// the film strip and thumbnails.
pub fn frames(path: &Path, at: &[f64], max: (u32, u32)) -> Result<Vec<Bitmap>, String> {
    let c = Clip::open(path)?;
    let k = (max.0 as f64 / c.w as f64)
        .min(max.1 as f64 / c.h as f64)
        .min(1.);
    let px = |n: u32| (n as f64 * k).round().max(1.) as u32;
    let mut order: Vec<usize> = (0..at.len()).collect();
    order.sort_by(|&i, &j| at[i].total_cmp(&at[j]));
    let mut out = vec![Bitmap::default(); at.len()];
    let mut to = order.iter();
    c.sample(order.iter().map(|&i| at[i]), (px(c.w), px(c.h)), &mut |p| {
        if let Some(&i) = to.next() {
            out[i] = p.crop(0, 0, p.w, p.h);
        }
        Ok(())
    })?;
    Ok(out)
}

/// Writes `range` as an MP4 file with its sound, `scale` times as large.
/// `progress(0.0..=1.0)` returns false to cancel. A cancelled or failed export
/// leaves no new file, and an older one at `out` as it was.
pub fn export_mp4(
    src: &Path,
    out: &Path,
    range: (f64, f64),
    scale: f32,
    progress: &dyn Fn(f32) -> bool,
) -> Result<(), String> {
    let c = Clip::open(src)?;
    let (a, b) = c.clamp(range)?;
    let even = |n: u32| ((n as f32 * scale / 2.).round() as u32).max(1) * 2;
    let size = (even(c.w), even(c.h));
    let same = size == (c.w, c.h);
    replace(out, |tmp| {
        // Players and web pages play only the first of two sound tracks.
        if same && a <= EPS && b >= c.secs - EPS && c.audio.len() < 2 {
            fs::copy(src, tmp).map_err(|e| e.to_string())?;
            return tell(progress, 1.);
        }
        c.write(tmp, (a, b), size, same && c.cuts_at(a, b), progress)
    })
}

/// Writes `range` as a GIF that loops forever, `scale` times as large.
/// `progress` and failures as in `export_mp4`.
pub fn export_gif(
    src: &Path,
    out: &Path,
    range: (f64, f64),
    fps: u32,
    scale: f32,
    progress: &dyn Fn(f32) -> bool,
) -> Result<(), String> {
    let c = Clip::open(src)?;
    let plan = Plan::new(&c, range, fps, scale)?;
    replace(out, |tmp| {
        let file = BufWriter::new(File::create(tmp).map_err(|e| e.to_string())?);
        let mut gif = gif::Encoder::new(file, plan.size.0, plan.size.1)?;
        let mut i = 0;
        c.sample(plan.times(0..plan.n), plan.size, &mut |p| {
            gif.frame(p, plan.delay(i))?;
            i += 1;
            tell(progress, i as f32 / plan.n as f32)
        })?;
        gif.finish()?.flush().map_err(|e| e.to_string())
    })
}

/// Expected GIF bytes, from encoding a few steps between neighbouring frames.
pub fn guess_gif(src: &Path, range: (f64, f64), fps: u32, scale: f32) -> Result<u64, String> {
    const PROBES: u32 = 16;
    let c = Clip::open(src)?;
    let plan = Plan::new(&c, range, fps, scale)?;
    let new = || gif::Encoder::new(Vec::new(), plan.size.0, plan.size.1);
    let (mut first, mut rest) = (new()?, new()?);
    let steps = plan.n - 1;
    let mut picks = vec![0];
    for i in 0..PROBES.min(steps) {
        let from = (steps as u64 * i as u64 / PROBES.min(steps) as u64) as u32;
        picks.extend([from, from + 1]);
    }
    picks.dedup();
    let (mut at, mut seen) = (0, 0);
    c.sample(plan.times(picks.iter().copied()), plan.size, &mut |p| {
        let i = picks[at];
        if at == 0 {
            first.frame(p, 1)?;
        }
        if at > 0 && picks[at - 1] + 1 == i {
            rest.frame(p, 1)?;
            seen += 1;
        } else {
            rest.assume(p);
        }
        at += 1;
        Ok(())
    })?;
    let bytes = (rest.finish()?.len() - new()?.finish()?.len()) as u64;
    Ok(first.finish()?.len() as u64 + bytes * u64::from(steps) / seen.max(1))
}

/// Which moments become GIF frames.
struct Plan {
    a: f64,
    secs: f64,
    fps: u32,
    n: u32,
    size: (u32, u32),
}

impl Plan {
    fn new(c: &Clip, range: (f64, f64), fps: u32, scale: f32) -> Result<Plan, String> {
        let (a, b) = c.clamp(range)?;
        // Viewers slow down frames shorter than 2/100 s.
        let fps = fps.clamp(1, 50);
        let px = |n: u32| ((n as f32 * scale).round() as u32).max(1);
        Ok(Plan {
            a,
            secs: b - a,
            fps,
            n: ((b - a) * fps as f64).round().max(1.) as u32,
            size: (px(c.w), px(c.h)),
        })
    }

    fn times<'a>(
        &'a self,
        frames: impl Iterator<Item = u32> + 'a,
    ) -> impl Iterator<Item = f64> + 'a {
        frames.map(|i| self.a + i as f64 / self.fps as f64)
    }

    /// Hundredths of a second frame `i` stays, rounded so that the sum is right.
    fn delay(&self, i: u32) -> u32 {
        let end = |i: u32| {
            if i == self.n {
                (self.secs * 100.).round() as u32
            } else {
                (i as f64 * 100. / self.fps as f64).round() as u32
            }
        };
        end(i + 1).saturating_sub(end(i))
    }
}

struct Clip {
    asset: Retained<AVURLAsset>,
    video: Retained<AVAssetTrack>,
    audio: Vec<Retained<AVAssetTrack>>,
    w: u32,
    h: u32,
    secs: f64,
}

impl Clip {
    #[allow(deprecated)] // Loading blocks; every caller here wants to wait.
    fn open(path: &Path) -> Result<Clip, String> {
        let url = NSURL::from_file_path(path).ok_or("movie path is not usable")?;
        unsafe {
            let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
            let video = asset
                .tracksWithMediaType(AVMediaTypeVideo.ok_or("no AVFoundation")?)
                .firstObject()
                .ok_or("file has no video")?;
            let audio = asset
                .tracksWithMediaType(AVMediaTypeAudio.ok_or("no AVFoundation")?)
                .to_vec();
            let (size, secs) = (video.naturalSize(), asset.duration().seconds());
            // Also turns away NaN.
            if !(size.width >= 1. && size.height >= 1. && secs > 0.) {
                return Err("movie is empty".into());
            }
            Ok(Clip {
                asset,
                video,
                audio,
                w: size.width as u32,
                h: size.height as u32,
                secs,
            })
        }
    }

    fn clamp(&self, (a, b): (f64, f64)) -> Result<(f64, f64), String> {
        let (a, b) = (a.max(0.), b.min(self.secs));
        if b - a > EPS {
            Ok((a, b))
        } else {
            Err("range is empty".into())
        }
    }

    /// Whether `a..b` can be cut without decoding: nothing before `a` is needed
    /// to show it, and no kept frame needs one after `b`.
    #[allow(deprecated)]
    fn cuts_at(&self, a: f64, b: f64) -> bool {
        unsafe {
            (b >= self.secs - EPS || !self.video.requiresFrameReordering())
                && self
                    .video
                    .makeSampleCursorWithPresentationTimeStamp(
                        self.video.samplePresentationTimeForTrackTime(time(a)),
                    )
                    .is_some_and(|c| c.currentSampleSyncInfo().sampleIsFullSync.as_bool())
        }
    }

    fn reader(&self, output: &AVAssetReaderOutput, (a, b): (f64, f64)) -> Result<Reader, String> {
        unsafe {
            let reader = AVAssetReader::assetReaderWithAsset_error(&self.asset)
                .map_err(|e| e.localizedDescription().to_string())?;
            output.setAlwaysCopiesSampleData(false);
            if !reader.canAddOutput(output) {
                return Err("movie cannot be decoded".into());
            }
            reader.addOutput(output);
            reader.setTimeRange(CMTimeRange::from_time_to_time(time(a), time(b)));
            let r = Reader {
                reader,
                output: output.retain(),
            };
            if r.reader.startReading() {
                Ok(r)
            } else {
                Err(r.error())
            }
        }
    }

    /// Decoded pictures, scaled to `size`.
    fn pictures(&self, range: (f64, f64), format: u32, size: (u32, u32)) -> Result<Reader, String> {
        let mut settings = vec![(cf(unsafe { kCVPixelBufferPixelFormatTypeKey }), int(format))];
        if size != (self.w, self.h) {
            settings.push((cf(unsafe { kCVPixelBufferWidthKey }), int(size.0)));
            settings.push((cf(unsafe { kCVPixelBufferHeightKey }), int(size.1)));
        }
        let output = unsafe {
            AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(
                &self.video,
                Some(&dict(&settings)),
            )
        };
        self.reader(&output, range)
    }

    /// Calls `f` with the picture on screen at each of the rising `times`.
    fn sample(
        &self,
        times: impl Iterator<Item = f64>,
        size: (u32, u32),
        f: &mut dyn FnMut(Pix) -> Result<(), String>,
    ) -> Result<(), String> {
        // The last picture stays when the sound goes on longer.
        let end = unsafe { self.video.timeRange().end().seconds() }.min(self.secs);
        let open = |t: f64| {
            let r = self.pictures((t, end), kCVPixelFormatType_32BGRA, size)?;
            let first = r.picture()?;
            Ok::<_, String>((r, first))
        };
        let (mut pictures, mut shown, mut packed) = (None, None, Vec::new());
        for t in times {
            let t = t.min(end - EPS).max(0.);
            autoreleasepool(|_| {
                let (reader, next) = match &mut pictures {
                    Some((_, Some((at, _)))) if self.key_between(*at, t) => {
                        shown = None;
                        pictures.insert(open(t)?)
                    }
                    Some(p) => p,
                    None => pictures.insert(open(t)?),
                };
                while let Some((at, _)) = next {
                    if shown.is_some() && *at > t + EPS {
                        break;
                    }
                    shown = next.take();
                    *next = reader.picture()?;
                }
                let (_, picture) = shown.as_ref().ok_or("no picture at that time")?;
                with_pixels(picture, &mut packed, f)
            })?;
        }
        Ok(())
    }

    /// Whether decoding can skip ahead: a picture that needs no other one comes
    /// well after `from` and not after `to`.
    #[allow(deprecated)]
    fn key_between(&self, from: f64, to: f64) -> bool {
        const WORTH: f64 = 0.5;
        if to - from < WORTH {
            return false;
        }
        unsafe {
            let at = |t| self.video.samplePresentationTimeForTrackTime(time(t));
            let from = at(from).seconds() + WORTH;
            let cursor = self.video.makeSampleCursorWithPresentationTimeStamp(at(to));
            cursor.is_some_and(|c| {
                while c.presentationTimeStamp().seconds() > from {
                    if c.currentSampleSyncInfo().sampleIsFullSync.as_bool() {
                        return true;
                    }
                    if c.stepInDecodeOrderByCount(-1) != -1 {
                        break;
                    }
                }
                false
            })
        }
    }

    fn write(
        &self,
        out: &Path,
        (a, b): (f64, f64),
        size: (u32, u32),
        pass: bool,
        progress: &dyn Fn(f32) -> bool,
    ) -> Result<(), String> {
        let url = NSURL::from_file_path(out).ok_or("output path is not usable")?;
        let writer = unsafe {
            AVAssetWriter::assetWriterWithURL_fileType_error(
                &url,
                AVFileTypeMPEG4.ok_or("no MP4 support")?,
            )
        }
        .map_err(|e| e.localizedDescription().to_string())?;
        let mut lanes = vec![self.video_lane((a, b), size, pass)?];
        lanes.extend(self.audio_lane((a, b))?);
        unsafe {
            for l in &lanes {
                if !writer.canAddInput(&l.input) {
                    return Err("MP4 file does not take this track".into());
                }
                writer.addInput(&l.input);
            }
            if !writer.startWriting() {
                return Err(broken(&writer));
            }
            writer.startSessionAtSourceTime(time(a));
        }
        let done = pump(&writer, &mut lanes, (a, b), progress);
        if done.is_err() {
            unsafe { writer.cancelWriting() };
            return done;
        }
        let (tx, rx) = channel();
        unsafe {
            writer.endSessionAtSourceTime(time(b));
            writer.finishWritingWithCompletionHandler(&RcBlock::new(move || {
                let _ = tx.send(());
            }));
            let _ = rx.recv();
            if writer.status() != AVAssetWriterStatus::Completed {
                return Err(broken(&writer));
            }
        }
        tell(progress, 1.)
    }

    fn video_lane(&self, range: (f64, f64), size: (u32, u32), pass: bool) -> Result<Lane, String> {
        let kind = unsafe { AVMediaTypeVideo }.ok_or("no AVFoundation")?;
        if pass {
            return self.pass_lane(kind, &self.video, range);
        }
        let reader = self.pictures(range, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, size)?;
        unsafe {
            let codec = if fits_h264(size.0, size.1) {
                AVVideoCodecTypeH264
            } else {
                AVVideoCodecTypeHEVC
            };
            // A fifth of a bit for each pixel at 60 fps: a limit for busy scenes,
            // still ones stay far below.
            let settings = dict(&[
                (key(AVVideoCodecKey)?, text(codec)?),
                (key(AVVideoWidthKey)?, int(size.0)),
                (key(AVVideoHeightKey)?, int(size.1)),
                (
                    key(AVVideoCompressionPropertiesKey)?,
                    dict(&[(key(AVVideoAverageBitRateKey)?, int(size.0 * size.1 * 12))]).into(),
                ),
            ]);
            let input = AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
                kind,
                Some(&settings),
            );
            let frames = AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(&input, None);
            Ok(Lane {
                reader,
                input,
                frames: Some(frames),
                last: None,
                done: false,
            })
        }
    }

    fn audio_lane(&self, range: (f64, f64)) -> Result<Option<Lane>, String> {
        let kind = unsafe { AVMediaTypeAudio }.ok_or("no AVFoundation")?;
        match &self.audio[..] {
            [] => Ok(None),
            [one] => self.pass_lane(kind, one, range).map(Some),
            all => unsafe {
                let mix = AVAssetReaderAudioMixOutput::assetReaderAudioMixOutputWithAudioTracks_audioSettings(
                    &NSArray::from_retained_slice(all),
                    None,
                );
                let settings = dict(&[
                    (
                        ns_string!("AVFormatIDKey"),
                        int(u32::from_be_bytes(*b"aac ")),
                    ),
                    (ns_string!("AVSampleRateKey"), int(48_000)),
                    (ns_string!("AVNumberOfChannelsKey"), int(2)),
                ]);
                Ok(Some(Lane {
                    reader: self.reader(&mix, range)?,
                    input: AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
                        kind,
                        Some(&settings),
                    ),
                    frames: None,
                    last: None,
                    done: false,
                }))
            },
        }
    }

    /// Moves encoded samples over as they are.
    fn pass_lane(
        &self,
        kind: &AVMediaType,
        track: &AVAssetTrack,
        range: (f64, f64),
    ) -> Result<Lane, String> {
        unsafe {
            let output = AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(
                track, None,
            );
            let format = track
                .formatDescriptions()
                .firstObject()
                .ok_or("track has no format")?;
            // SAFETY: Documented to hold CMFormatDescription objects.
            let format: &CMFormatDescription = &*Retained::as_ptr(&format).cast();
            Ok(Lane {
                reader: self.reader(&output, range)?,
                input: AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings_sourceFormatHint(
                    kind,
                    None,
                    Some(format),
                ),
                frames: None,
                last: None,
                done: false,
            })
        }
    }
}

struct Reader {
    reader: Retained<AVAssetReader>,
    output: Retained<AVAssetReaderOutput>,
}

impl Reader {
    fn error(&self) -> String {
        unsafe { self.reader.error() }.map_or_else(
            || "reading the movie failed".into(),
            |e| e.localizedDescription().to_string(),
        )
    }

    /// The next piece of the track, None at the end.
    fn sample(&self) -> Result<Option<Retained<CMSampleBuffer>>, String> {
        let s = unsafe { self.output.copyNextSampleBuffer() };
        if s.is_none() && unsafe { self.reader.status() } == AVAssetReaderStatus::Failed {
            return Err(self.error());
        }
        Ok(s)
    }

    /// The next decoded picture and its time in seconds.
    fn picture(&self) -> Result<Option<(f64, CFRetained<CVPixelBuffer>)>, String> {
        while let Some(s) = self.sample()? {
            // Buffers without a picture only carry marks.
            if let Some(p) = unsafe { s.image_buffer() } {
                return Ok(Some((unsafe { s.presentation_time_stamp().seconds() }, p)));
            }
        }
        Ok(None)
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        unsafe { self.reader.cancelReading() };
    }
}

/// One track on its way from the source to the new file.
struct Lane {
    reader: Reader,
    input: Retained<AVAssetWriterInput>,
    /// Set when the pictures are encoded again.
    frames: Option<Retained<AVAssetWriterInputPixelBufferAdaptor>>,
    /// The last picture encoded and its time.
    last: Option<(f64, CFRetained<CVPixelBuffer>)>,
    done: bool,
}

/// Moves every lane to its end, as the writer asks for samples.
fn pump(
    writer: &AVAssetWriter,
    lanes: &mut [Lane],
    (a, b): (f64, f64),
    progress: &dyn Fn(f32) -> bool,
) -> Result<(), String> {
    // Passed samples come in decoding order, which is not quite rising.
    let mut far = 0f32;
    while lanes.iter().any(|l| !l.done) {
        let mut idle = true;
        for (i, l) in lanes.iter_mut().enumerate() {
            if l.done || !unsafe { l.input.isReadyForMoreMediaData() } {
                continue;
            }
            idle = false;
            let at = autoreleasepool(|_| l.step(a, b))?;
            if let (0, Some(at)) = (i, at) {
                far = far.max(((at - a) / (b - a)).min(1.) as f32);
                tell(progress, far)?;
            }
        }
        if unsafe { writer.status() } != AVAssetWriterStatus::Writing {
            return Err(broken(writer));
        }
        if idle {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    Ok(())
}

impl Lane {
    /// Moves one sample; returns its time, None at the end.
    fn step(&mut self, a: f64, b: f64) -> Result<Option<f64>, String> {
        let at = if let Some(frames) = &self.frames {
            const FRAME: f64 = 1. / 60.;
            let next = match self.reader.picture()? {
                // The first picture may have been on screen before the cut.
                Some((at, p)) if at < b - EPS => Some((at.max(a), p)),
                // With a sound track the last picture has to be held up to `b`.
                _ => self
                    .last
                    .take()
                    .filter(|(at, _)| b - at > 2. * FRAME)
                    .map(|(_, p)| (b - FRAME, p)),
            };
            next.map(|(at, p)| {
                unsafe { frames.appendPixelBuffer_withPresentationTime(&p, time(at)) };
                self.last = Some((at, p));
                at
            })
        } else {
            match self.reader.sample()? {
                Some(s) => {
                    let at = unsafe { s.presentation_time_stamp().seconds() };
                    unsafe { self.input.appendSampleBuffer(&s) };
                    Some(at)
                }
                None => None,
            }
        };
        if at.is_none() {
            unsafe { self.input.markAsFinished() };
            self.done = true;
        }
        Ok(at)
    }
}

/// Plays `a..b` over and over. Main thread only.
pub struct Player {
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    output: Retained<AVPlayerItemVideoOutput>,
    a: f64,
    b: f64,
    playing: bool,
    /// Where to go once the seek under way has arrived.
    next: Option<f64>,
    /// Where the seek under way goes.
    target: f64,
    seeking: Arc<AtomicBool>,
}

impl Player {
    /// Loads the movie and stands still at `a`.
    pub fn open(path: &Path, a: f64, b: f64) -> Result<Player, String> {
        let mtm = MainThreadMarker::new().ok_or("player is for the main thread")?;
        let c = Clip::open(path)?;
        let (a, b) = c.clamp((a, b))?;
        unsafe {
            // GPUI turns the planes into RGB with the BT.601 matrix.
            let colors = dict(&[
                (
                    key(AVVideoColorPrimariesKey)?,
                    text(AVVideoColorPrimaries_ITU_R_709_2)?,
                ),
                (
                    key(AVVideoTransferFunctionKey)?,
                    text(AVVideoTransferFunction_ITU_R_709_2)?,
                ),
                (
                    key(AVVideoYCbCrMatrixKey)?,
                    text(AVVideoYCbCrMatrix_ITU_R_601_4)?,
                ),
            ]);
            let settings = dict(&[
                (
                    cf(kCVPixelBufferPixelFormatTypeKey),
                    int(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange),
                ),
                (cf(kCVPixelBufferIOSurfacePropertiesKey), dict(&[]).into()),
                (
                    cf(kCVPixelBufferMetalCompatibilityKey),
                    NSNumber::new_bool(true).into(),
                ),
                (key(AVVideoColorPropertiesKey)?, colors.into()),
            ]);
            let output = AVPlayerItemVideoOutput::initWithOutputSettings(
                AVPlayerItemVideoOutput::alloc(),
                Some(&settings),
            );
            let item = AVPlayerItem::playerItemWithAsset(&c.asset, mtm);
            item.addOutput(&output);
            let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
            player.setActionAtItemEnd(AVPlayerActionAtItemEnd::None);
            let mut p = Player {
                player,
                item,
                output,
                a,
                b,
                playing: false,
                next: None,
                target: a,
                seeking: Arc::new(AtomicBool::new(false)),
            };
            p.mute(false);
            p.seek(a);
            Ok(p)
        }
    }

    /// Changes the part that is played; the current time moves into it.
    pub fn set_range(&mut self, a: f64, b: f64) {
        let t = self.time();
        (self.a, self.b) = (a, b.max(a));
        if t < a || t > self.b {
            self.seek(t);
        }
    }

    pub fn play(&mut self) {
        self.playing = true;
        if self.time() >= self.b - EPS {
            self.seek(self.a);
        }
        unsafe { self.player.play() };
    }

    pub fn pause(&mut self) {
        self.playing = false;
        unsafe { self.player.pause() };
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Without sound; a test run (see `probe`) never has any.
    pub fn mute(&self, on: bool) {
        let test = cfg!(debug_assertions) && std::env::var_os("MC_PROBE").is_some();
        unsafe { self.player.setMuted(on || test) };
    }

    /// Whether every seek has arrived.
    pub fn settled(&self) -> bool {
        self.next.is_none() && !self.seeking.load(Ordering::Acquire)
    }

    /// Goes to the exact moment, kept inside the range. While one seek is under
    /// way only the latest wish is kept, so that dragging shows pictures.
    pub fn seek(&mut self, secs: f64) {
        let t = secs.max(self.a).min(self.b);
        if self.seeking.swap(true, Ordering::AcqRel) {
            self.next = Some(t);
            return;
        }
        (self.next, self.target) = (None, t);
        let seeking = self.seeking.clone();
        let done = RcBlock::new(move |_: Bool| seeking.store(false, Ordering::Release));
        unsafe {
            self.player
                .seekToTime_toleranceBefore_toleranceAfter_completionHandler(
                    time(t),
                    kCMTimeZero,
                    kCMTimeZero,
                    &done,
                )
        }
    }

    /// Seconds from the start of the file.
    pub fn time(&self) -> f64 {
        if let Some(t) = self.next {
            return t;
        }
        if self.seeking.load(Ordering::Acquire) {
            return self.target;
        }
        unsafe { self.item.currentTime().seconds() }.clamp(self.a, self.b)
    }

    /// Called once per display frame: wraps around at `b` and returns the new
    /// picture, None while it has not changed. 420YpCbCr8BiPlanarFullRange,
    /// IOSurface and Metal compatible.
    pub fn frame(&mut self) -> Option<CFRetained<CVPixelBuffer>> {
        if !self.seeking.load(Ordering::Acquire) {
            if let Some(t) = self.next.take() {
                self.seek(t);
            } else if self.playing && self.time() >= self.b - EPS {
                self.seek(self.a);
            }
        }
        unsafe {
            let now = self.output.itemTimeForHostTime(CACurrentMediaTime());
            if !self.output.hasNewPixelBufferForItemTime(now) {
                return None;
            }
            self.output
                .copyPixelBufferForItemTime_itemTimeForDisplay(now, std::ptr::null_mut())
                .map(Into::into)
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe { self.player.pause() };
    }
}

/// Lets `make` write a file beside `out` and moves it there when it succeeds.
fn replace(out: &Path, make: impl FnOnce(&Path) -> Result<(), String>) -> Result<(), String> {
    let name = out.file_name().ok_or("output path has no file name")?;
    let tmp = out.with_file_name(format!(
        ".{}-{}",
        std::process::id(),
        name.to_string_lossy()
    ));
    let _ = fs::remove_file(&tmp);
    let done = make(&tmp).and_then(|()| fs::rename(&tmp, out).map_err(|e| e.to_string()));
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    done
}

fn tell(progress: &dyn Fn(f32) -> bool, part: f32) -> Result<(), String> {
    if progress(part) {
        Ok(())
    } else {
        Err("cancelled".into())
    }
}

fn broken(writer: &AVAssetWriter) -> String {
    unsafe { writer.error() }.map_or_else(
        || "writing the movie failed".into(),
        |e| e.localizedDescription().to_string(),
    )
}

/// Hands the picture to `f`; `packed` is reused when rows have padding.
fn with_pixels(
    picture: &CVPixelBuffer,
    packed: &mut Vec<u8>,
    f: &mut dyn FnMut(Pix) -> Result<(), String>,
) -> Result<(), String> {
    let lock = CVPixelBufferLockFlags::ReadOnly;
    if unsafe { CVPixelBufferLockBaseAddress(picture, lock) } != 0 {
        return Err("picture is not readable".into());
    }
    let (w, h) = (
        CVPixelBufferGetWidth(picture),
        CVPixelBufferGetHeight(picture),
    );
    let stride = CVPixelBufferGetBytesPerRow(picture);
    let done = match NonNull::new(CVPixelBufferGetBaseAddress(picture).cast::<u8>()) {
        None => Err("picture has no pixels".into()),
        Some(p) => {
            // SAFETY: The buffer is locked and holds `h` rows of `stride` bytes.
            let data = unsafe { std::slice::from_raw_parts(p.as_ptr(), stride * h) };
            let data = if stride == w * 4 {
                data
            } else {
                packed.clear();
                for row in data.chunks_exact(stride) {
                    packed.extend_from_slice(&row[..w * 4]);
                }
                packed
            };
            f(Pix::new(w as u32, h as u32, data))
        }
    };
    unsafe { CVPixelBufferUnlockBaseAddress(picture, lock) };
    done
}

/// Fine enough for a 60 Hz frame time to survive the way there and back.
fn time(secs: f64) -> CMTime {
    unsafe { CMTime::with_seconds(secs, 1_000_000) }
}

type Settings = NSDictionary<NSString, AnyObject>;

fn dict(pairs: &[(&NSString, Retained<AnyObject>)]) -> Retained<Settings> {
    let keys: Vec<&NSString> = pairs.iter().map(|p| p.0).collect();
    let values: Vec<&AnyObject> = pairs.iter().map(|p| &*p.1).collect();
    NSDictionary::from_slices(&keys, &values)
}

fn int(n: u32) -> Retained<AnyObject> {
    NSNumber::new_u32(n).into()
}

fn key(k: Option<&'static NSString>) -> Result<&'static NSString, String> {
    k.ok_or_else(|| "no AVFoundation".into())
}

fn text(v: Option<&'static NSString>) -> Result<Retained<AnyObject>, String> {
    Ok(key(v)?.retain().into())
}

fn cf(k: &'static objc2_core_foundation::CFString) -> &'static NSString {
    // SAFETY: CFString and NSString are the same class.
    unsafe { &*std::ptr::from_ref(k).cast() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gif_delays_add_up() {
        for (secs, fps) in [(5., 15), (4.987, 15), (61.3, 30), (0.02, 10), (2., 50)] {
            let p = Plan {
                a: 0.,
                secs,
                fps,
                n: (secs * fps as f64).round().max(1.) as u32,
                size: (1, 1),
            };
            let sum: u32 = (0..p.n).map(|i| p.delay(i)).sum();
            assert_eq!(sum, (secs * 100.).round() as u32);
            // Never more than half a hundredth away from the true moment.
            let mut at = 0;
            for i in 0..p.n {
                assert!((at as f64 / 100. - i as f64 / fps as f64).abs() <= 0.005 + 1e-9);
                at += p.delay(i);
            }
        }
    }

    #[test]
    fn failed_file_is_removed_and_old_one_kept() {
        let out = std::env::temp_dir().join(format!("mc-movie-test-{}", std::process::id()));
        fs::write(&out, "old").unwrap();
        let mut seen = None;
        let done = replace(&out, |tmp| {
            seen = Some(tmp.to_path_buf());
            fs::write(tmp, "half").map_err(|e| e.to_string())?;
            Err("cancelled".into())
        });
        assert_eq!(done, Err("cancelled".into()));
        assert!(!seen.unwrap().exists());
        assert_eq!(fs::read(&out).unwrap(), b"old");
        assert_eq!(
            replace(&out, |tmp| fs::write(tmp, "new").map_err(|e| e.to_string())),
            Ok(())
        );
        assert_eq!(fs::read(&out).unwrap(), b"new");
        fs::remove_file(&out).unwrap();
    }
}
