//! `LayerSurface`: a screen-sized picture for a layered window, pushed a changed part at a time.

use crate::gfx::{Bitmap, DibSection, Point, Rect};
use windows::Win32::Foundation::HWND;

/// A screen-sized 32-bit picture kept for a layered window: drawn into in place and pushed to the window, only the
/// changed part each time, so redrawing one icon on a full-screen window stays cheap.
pub struct LayerSurface {
    // Field order is drop order: the GDI+ bitmap over the DIB's pixels goes before the DIB.
    bitmap: Bitmap,
    dib: DibSection,
}

impl LayerSurface {
    /// A transparent `w` x `h` surface (at least 1 x 1). Panics only if Windows cannot make the DIB (out of memory).
    pub fn new(w: i32, h: i32) -> LayerSurface {
        let dib = DibSection::new(w, h).expect("CreateDIBSection failed");
        // The same pixels seen by GDI+: premultiplied alpha, as UpdateLayeredWindow wants.
        let bitmap = dib.bitmap();
        LayerSurface { bitmap, dib }
    }
    /// C# `Bitmap`: draw into it with `Graphics::from_image`.
    pub fn bitmap(&self) -> &Bitmap {
        &self.bitmap
    }
    pub fn width(&self) -> i32 {
        self.dib.width()
    }
    pub fn height(&self) -> i32 {
        self.dib.height()
    }
    /// Shows the picture's `dirty` part (or all of it) in the window at `at`. A dirty rectangle is refused when the
    /// window has not been shown whole once (or moved): then all of it is pushed.
    pub fn push(&self, hwnd: HWND, at: Point, dirty: Option<Rect>) {
        self.dib.push(hwnd, at, dirty, 255);
    }
}
