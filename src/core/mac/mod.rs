//! macOS, called directly: screen, pictures, permissions, the clipboard.

pub mod ax;
pub mod draw;
pub mod movie;
pub mod ocr;
pub mod picture;
pub mod record;
pub mod screen;
pub mod system;
pub mod windows;

use std::sync::mpsc;
use std::time::Duration;

/// A framework object handed from a callback's thread to the one waiting for it.
struct Moved<T>(T);
unsafe impl<T> Send for Moved<T> {}

/// Runs `start` with a one-shot reply and blocks until the reply comes.
fn wait<T>(what: &str, start: impl FnOnce(Box<dyn Fn(T) + 'static>)) -> Result<T, String>
where
    T: 'static,
{
    let (tx, rx) = mpsc::channel();
    start(Box::new(move |v| {
        let _ = tx.send(Moved(v));
    }));
    rx.recv_timeout(Duration::from_secs(5))
        .map(|v| v.0)
        .map_err(|_| format!("{what}: no answer"))
}
