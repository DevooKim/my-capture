//! Memory for pictures.

use std::alloc::{GlobalAlloc, Layout, System};
use std::ptr::null_mut;

/// A picture of the screen is 20 MB, and macOS's malloc keeps freed blocks of
/// that size: after thirty captures the app held 370 MB of nothing. Big blocks
/// come from the kernel instead and go back to it at once.
pub struct Pages;

const BIG: usize = 1 << 20;

fn big(layout: &Layout) -> bool {
    layout.size() >= BIG
}

unsafe impl GlobalAlloc for Pages {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !big(&layout) {
            return System.alloc(layout);
        }
        let kind = libc::MAP_PRIVATE | libc::MAP_ANON;
        let to = libc::PROT_READ | libc::PROT_WRITE;
        match libc::mmap(null_mut(), layout.size(), to, kind, -1, 0) {
            libc::MAP_FAILED => null_mut(),
            at => at.cast(),
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if big(&layout) {
            // New pages are zero already.
            self.alloc(layout)
        } else {
            System.alloc_zeroed(layout)
        }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        if big(&layout) {
            libc::munmap(at.cast(), layout.size());
        } else {
            System.dealloc(at, layout);
        }
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let new = Layout::from_size_align_unchecked(size, layout.align());
        if !big(&layout) && !big(&new) {
            return System.realloc(at, layout, size);
        }
        let to = self.alloc(new);
        if !to.is_null() {
            to.copy_from_nonoverlapping(at, layout.size().min(size));
            self.dealloc(at, layout);
        }
        to
    }
}
