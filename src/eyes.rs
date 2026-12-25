//! What the app sees. A debug build can be given a picture instead of the
//! screen (see `probe`), so tests never touch the person's own screen.

use mccore::geom::Rect;
use mccore::mac::record::{Options, Recorder};
use mccore::mac::screen::{self, Display, Shot};
use mccore::mac::windows::{self, Window};

#[cfg(debug_assertions)]
use crate::probe;

pub fn displays() -> Vec<Display> {
    #[cfg(debug_assertions)]
    match (probe::fake(), probe::only_display()) {
        (Some(fake), _) => return vec![fake.display],
        (None, Some(id)) => {
            let mut all = screen::displays();
            all.retain(|d| d.id == id);
            return all;
        }
        _ => {}
    }
    screen::displays()
}

pub fn allowed() -> bool {
    #[cfg(debug_assertions)]
    if let Some(fake) = probe::fake() {
        return fake.allowed();
    }
    screen::allowed()
}

/// A picture of the display, or of `area` in points from its top left.
/// `ours` leaves this app's own windows out.
pub fn shoot(d: &Display, area: Option<Rect>, ours: bool) -> Result<Shot, String> {
    #[cfg(debug_assertions)]
    if let Some(fake) = probe::fake() {
        return fake.shoot(area);
    }
    screen::shoot(d, area, ours)
}

pub fn shoot_window(id: u32, k: f32) -> Result<Shot, String> {
    #[cfg(debug_assertions)]
    if let Some(fake) = probe::fake() {
        return fake.shoot_window(id);
    }
    screen::shoot_window(id, k)
}

pub fn windows() -> Vec<Window> {
    #[cfg(debug_assertions)]
    if let Some(fake) = probe::fake() {
        return fake.windows();
    }
    windows::list()
}

/// A running recording. None in a test run, where the movie is already there.
pub struct Recording(Option<Recorder>);

/// Blocks until frames are being written.
pub fn record(o: &Options) -> Result<Recording, String> {
    #[cfg(debug_assertions)]
    if let Some(fake) = probe::fake() {
        return fake.record(&o.out).map(|()| Recording(None));
    }
    Recorder::start(o).map(|r| Recording(Some(r)))
}

impl Recording {
    /// Whether it ended by itself.
    pub fn over(&mut self) -> bool {
        self.0.as_mut().is_some_and(Recorder::over)
    }

    /// Blocks until the file is complete and readable.
    pub fn stop(self) -> Result<(), String> {
        self.0.map_or(Ok(()), Recorder::stop)
    }
}
