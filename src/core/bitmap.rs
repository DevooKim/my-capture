//! Pixels in memory: 8-bit BGRA, rows packed, alpha not premultiplied. The
//! same layout GPUI uploads, so a capture is never converted for the screen.

/// Borrowed pixels.
#[derive(Clone, Copy)]
pub struct Pix<'a> {
    pub w: u32,
    pub h: u32,
    pub data: &'a [u8],
}

impl<'a> Pix<'a> {
    pub fn new(w: u32, h: u32, data: &'a [u8]) -> Self {
        assert_eq!(data.len(), w as usize * h as usize * 4);
        Self { w, h, data }
    }

    pub fn row(&self, y: u32) -> &'a [u8] {
        let n = self.w as usize * 4;
        &self.data[y as usize * n..][..n]
    }

    /// Blue, green, red, alpha.
    pub fn at(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * self.w as usize + x as usize) * 4;
        self.data[i..i + 4].try_into().unwrap()
    }

    /// A copy of the part inside the image; out-of-range sizes are cut.
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Bitmap {
        let (x, y) = (x.min(self.w), y.min(self.h));
        let (w, h) = (w.min(self.w - x), h.min(self.h - y));
        let mut data = Vec::with_capacity(w as usize * h as usize * 4);
        for row in y..y + h {
            data.extend_from_slice(&self.row(row)[x as usize * 4..][..w as usize * 4]);
        }
        Bitmap { w, h, data }
    }
}

/// Owned pixels.
#[derive(Clone, Default)]
pub struct Bitmap {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl Bitmap {
    pub fn pix(&self) -> Pix<'_> {
        Pix::new(self.w, self.h, &self.data)
    }
}
