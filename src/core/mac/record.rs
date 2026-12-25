//! Records one part of a display to an MP4 file. The system captures, encodes
//! in hardware and writes the file; no frame passes through this process.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_av_foundation::{AVFileTypeMPEG4, AVVideoCodecTypeH264, AVVideoCodecTypeHEVC};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{kCGColorSpaceSRGB, kCGDisplayStreamYCbCrMatrix_ITU_R_709_2};
use objc2_core_media::CMTime;
use objc2_core_video::kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
use objc2_foundation::{
    ns_string, NSActivityOptions, NSArray, NSError, NSObject, NSObjectProtocol, NSProcessInfo,
    NSURL,
};
use objc2_screen_capture_kit::{
    SCContentFilter, SCRecordingOutput, SCRecordingOutputConfiguration, SCRecordingOutputDelegate,
    SCRunningApplication, SCStream, SCStreamConfiguration, SCStreamDelegate,
};

use super::movie;
use super::screen::{self, content};
use crate::geom::{rect, Rect};

/// How long any single answer of the capture service is waited for.
const PATIENCE: Duration = Duration::from_secs(10);

/// What to record.
pub struct Options {
    /// CGDirectDisplayID.
    pub display: u32,
    /// Points, from that display's top left.
    pub area: Rect,
    /// Pixels per point.
    pub scale: f32,
    /// Everything the Mac plays, except this app.
    pub sound: bool,
    /// The default microphone.
    pub mic: bool,
    /// The MP4 file to write; an existing one is replaced.
    pub out: PathBuf,
}

enum Event {
    Started,
    Finished,
    Failed(String),
}

define_class!(
    // SAFETY: NSObject has no subclassing rules, and there is no Drop.
    #[unsafe(super(NSObject))]
    #[ivars = Sender<Event>]
    struct Watcher;

    unsafe impl NSObjectProtocol for Watcher {}

    unsafe impl SCStreamDelegate for Watcher {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _: &SCStream, e: &NSError) {
            self.tell(Event::Failed(reason(e)));
        }
    }

    unsafe impl SCRecordingOutputDelegate for Watcher {
        #[unsafe(method(recordingOutputDidStartRecording:))]
        fn started(&self, _: &SCRecordingOutput) {
            self.tell(Event::Started);
        }

        #[unsafe(method(recordingOutput:didFailWithError:))]
        fn failed(&self, _: &SCRecordingOutput, e: &NSError) {
            self.tell(Event::Failed(reason(e)));
        }

        #[unsafe(method(recordingOutputDidFinishRecording:))]
        fn finished(&self, _: &SCRecordingOutput) {
            self.tell(Event::Finished);
        }
    }
);

impl Watcher {
    fn new(tx: Sender<Event>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(tx);
        unsafe { msg_send![super(this), init] }
    }

    fn tell(&self, e: Event) {
        // Nobody listens any more once `stop` has returned.
        let _ = self.ivars().send(e);
    }
}

/// A recording that is running.
pub struct Recorder {
    stream: Retained<SCStream>,
    // The stream does not keep its delegate alive.
    _watcher: Retained<Watcher>,
    /// Keeps the display on: when it sleeps, the recording ends.
    awake: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    events: Receiver<Event>,
    /// What `over` found out before `stop` asked.
    last: Option<Event>,
    out: PathBuf,
}

// SAFETY: SCStream may be used from any thread, and the watcher only sends on
// a channel.
unsafe impl Send for Recorder {}

impl Recorder {
    /// Blocks until frames are being written. Called on a background thread.
    /// This app's windows, later ones too, stay out of the picture if one of
    /// them is on the screen by now.
    pub fn start(o: &Options) -> Result<Recorder, String> {
        let url = NSURL::from_file_path(&o.out).ok_or("output path is not usable")?;
        let me = std::process::id() as i32;
        let is_ours = |a: &SCRunningApplication| unsafe { a.processID() } == me;
        let mut found = content()?;
        // A window opened just now takes a moment to get on the screen.
        for _ in 0..10 {
            if unsafe { found.applications() }.iter().any(|a| is_ours(&a)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
            found = content()?;
        }
        let display = unsafe { found.displays() }
            .iter()
            .find(|d| unsafe { d.displayID() } == o.display)
            .ok_or("display is not there")?;
        let bounds = unsafe { display.frame() }.size;
        let (area, w, h) = fit(o.area, o.scale, bounds.width as f32, bounds.height as f32)
            .ok_or("area is empty")?;

        let apps = unsafe { found.applications() };
        let ours: Vec<_> = apps.iter().filter(|a| is_ours(a)).collect();
        let filter = unsafe {
            SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                SCContentFilter::alloc(),
                &display,
                &NSArray::from_retained_slice(&ours),
                &NSArray::new(),
            )
        };

        let (tx, events) = channel();
        let watcher = Watcher::new(tx);
        let (stream, output) = unsafe {
            let c = SCStreamConfiguration::new();
            c.setSourceRect(CGRect::new(
                CGPoint::new(area.x.into(), area.y.into()),
                CGSize::new(area.w.into(), area.h.into()),
            ));
            c.setWidth(w as usize);
            c.setHeight(h as usize);
            c.setMinimumFrameInterval(CMTime::new(1, 60));
            // The encoder's own format, in the colours the rest of the app reads.
            c.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
            c.setColorSpaceName(kCGColorSpaceSRGB);
            c.setColorMatrix(kCGDisplayStreamYCbCrMatrix_ITU_R_709_2);
            c.setShowsCursor(true);
            c.setCapturesAudio(o.sound);
            c.setExcludesCurrentProcessAudio(true);
            c.setCaptureMicrophone(o.mic);

            let f = SCRecordingOutputConfiguration::new();
            f.setOutputURL(&url);
            f.setOutputFileType(AVFileTypeMPEG4.ok_or("no MP4 support")?);
            let codec = if movie::fits_h264(w, h) {
                AVVideoCodecTypeH264
            } else {
                AVVideoCodecTypeHEVC
            };
            f.setVideoCodecType(codec.ok_or("no video codec")?);
            (
                SCStream::initWithFilter_configuration_delegate(
                    SCStream::alloc(),
                    &filter,
                    &c,
                    Some(ProtocolObject::from_ref(&*watcher)),
                ),
                SCRecordingOutput::initWithConfiguration_delegate(
                    SCRecordingOutput::alloc(),
                    &f,
                    ProtocolObject::from_ref(&*watcher),
                ),
            )
        };

        remove(&o.out)?;
        unsafe { stream.addRecordingOutput_error(&output) }.map_err(|e| reason(&e))?;
        let r = Recorder {
            stream,
            _watcher: watcher,
            awake: NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                NSActivityOptions::UserInitiated | NSActivityOptions::IdleDisplaySleepDisabled,
                ns_string!("recording the screen"),
            ),
            events,
            last: None,
            out: o.out.clone(),
        };
        let started = r.begin();
        if started.is_err() {
            let _ = r.halt();
            let _ = remove(&r.out);
        }
        started.map(|()| r)
    }

    /// Whether it ended by itself: the display went away, the disk is full.
    pub fn over(&mut self) -> bool {
        if self.last.is_none() {
            self.last = self.events.try_recv().ok();
        }
        self.last.is_some()
    }

    /// Blocks until the file is complete and readable.
    pub fn stop(mut self) -> Result<(), String> {
        // The stream may have ended by itself; the file decides.
        let halted = self.halt();
        let end = Instant::now() + PATIENCE;
        let mut why = halted.err();
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let next = self
                .last
                .take()
                .map_or_else(|| self.events.recv_timeout(left), Ok);
            match next {
                Ok(Event::Started) => {}
                Ok(Event::Finished) => break,
                Ok(Event::Failed(e)) => {
                    why = Some(e);
                    // The file may be closed a moment after the stream broke.
                    if movie::info(&self.out).is_ok() {
                        break;
                    }
                }
                Err(_) => {
                    why.get_or_insert_with(|| "recording did not finish".into());
                    break;
                }
            }
        }
        movie::info(&self.out)
            .map(|_| ())
            .map_err(|e| why.unwrap_or(e))
    }

    fn begin(&self) -> Result<(), String> {
        ask(|done| unsafe { self.stream.startCaptureWithCompletionHandler(Some(done)) })?;
        match self.events.recv_timeout(PATIENCE) {
            Ok(Event::Started) => Ok(()),
            Ok(Event::Failed(e)) => Err(e),
            Ok(Event::Finished) => Err("recording ended at once".into()),
            Err(_) => Err("recording did not start".into()),
        }
    }

    fn halt(&self) -> Result<(), String> {
        ask(|done| unsafe { self.stream.stopCaptureWithCompletionHandler(Some(done)) })
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        unsafe { NSProcessInfo::processInfo().endActivity(&self.awake) };
    }
}

/// The part of a display that whole, even numbers of pixels cover, and those
/// numbers, so that nothing is scaled. None when the area misses the display.
fn fit(area: Rect, scale: f32, w: f32, h: f32) -> Option<(Rect, u32, u32)> {
    let a = area.intersect(rect(0., 0., w, h)).scale(scale);
    if a.is_empty() || !scale.is_finite() {
        return None;
    }
    let span = |at: f32, len: f32, max: f32| {
        let len = ((len / 2.).round() * 2.).max(2.);
        (at.round().min(max * scale - len).max(0.), len)
    };
    let ((x, pw), (y, ph)) = (span(a.x, a.w, w), span(a.y, a.h, h));
    Some((rect(x, y, pw, ph).scale(1. / scale), pw as u32, ph as u32))
}

/// Starts something that ends with an error or null, and waits for that.
fn ask(run: impl FnOnce(&DynBlock<dyn Fn(*mut NSError)>)) -> Result<(), String> {
    let (tx, rx) = channel();
    run(&RcBlock::new(move |e: *mut NSError| {
        let _ = tx.send(if e.is_null() {
            Ok(())
        } else {
            Err(screen::reason(e))
        });
    }));
    rx.recv_timeout(PATIENCE)
        .map_err(|_| "capture service did not answer")?
}

fn reason(e: &NSError) -> String {
    format!("{} ({})", e.localizedDescription(), e.code())
}

fn remove(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_even_and_nothing_is_scaled() {
        for (area, scale) in [
            (rect(10.25, 3.3, 101.3, 57.7), 2.),
            (rect(10., 3., 101., 57.), 1.),
            (rect(1400., 880., 300., 300.), 2.),
            (rect(-20., -20., 41., 41.), 1.),
            (rect(1439., 899., 1., 1.), 1.),
            (rect(5., 5., 0.2, 0.2), 1.),
        ] {
            let (r, w, h) = fit(area, scale, 1440., 900.).unwrap();
            assert_eq!((w % 2, h % 2), (0, 0));
            assert!((r.w * scale - w as f32).abs() < 1e-3 && (r.h * scale - h as f32).abs() < 1e-3);
            assert!((r.x * scale).fract().min(1. - (r.x * scale).fract()) < 1e-3);
            assert!(rect(0., 0., 1440., 900.).covers(r, 1e-3), "{r:?}");
        }
    }

    #[test]
    fn nothing_to_record() {
        assert!(fit(rect(2000., 0., 10., 10.), 2., 1440., 900.).is_none());
        assert!(fit(rect(0., 0., 0., 10.), 2., 1440., 900.).is_none());
        assert!(fit(rect(0., 0., 10., 10.), 0., 1440., 900.).is_none());
        assert!(fit(rect(0., 0., 10., 10.), f32::NAN, 1440., 900.).is_none());
    }
}
