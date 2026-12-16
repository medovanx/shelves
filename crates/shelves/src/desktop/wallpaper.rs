//! `Wallpaper`: the blurred wallpaper behind shelves (`IDesktopWallpaper` comes from the windows crate:
//! `desktop::shell_com::IDesktopWallpaper`).

use crate::desktop::shell_com::{DesktopWallpaper, IDesktopWallpaper};
use crate::forms::Event;
use crate::gfx::{Bitmap, Color, Graphics, ImageLockMode, InterpolationMode, PixelFormat, Rect, RectF};
use crate::services::Log;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::core::{HSTRING, PWSTR};

/// A blurred copy of each monitor's wallpaper, drawn behind shelves as their frosted glass. Windows' own blur does not
/// reach per-pixel-alpha windows, and the only thing behind a shelf is the wallpaper, so drawing it ourselves looks
/// the same and works on every build.
pub struct Wallpaper {
    /// Per monitor rectangle: the key it was made from (path, colour, position) and the blurred picture.
    pub(crate) cache: RefCell<HashMap<Rect, (String, Rc<Bitmap>)>>,
    pub(crate) override_image: RefCell<Option<Rc<Bitmap>>>,
    /// Raised when a monitor's wallpaper changed (a new picture, slideshow, colour).
    pub changed: Event<()>,
}

impl Wallpaper {
    /// Blur at an eighth of the size: fast, and the upscale smooths it further.
    pub const SHRINK: i32 = 8;

    pub fn new() -> Wallpaper {
        Wallpaper { cache: RefCell::new(HashMap::new()), override_image: RefCell::new(None), changed: Event::new() }
    }
    /// For --shots: a made-up wallpaper (already blurred) used for every monitor.
    pub fn override_image(&self) -> Option<Rc<Bitmap>> {
        self.override_image.borrow().clone()
    }
    pub fn set_override(&self, b: Option<Rc<Bitmap>>) {
        *self.override_image.borrow_mut() = b;
    }
    /// The blurred wallpaper of the monitor containing `monitor`, at an eighth of its size.
    pub fn blurred(&self, monitor: Rect) -> Option<Rc<Bitmap>> {
        if let Some(o) = self.override_image() {
            return Some(o);
        }
        // C# caught COMException, IOException, ArgumentException and OutOfMemoryException here: logged, no picture
        // (the shelf then paints fully opaque).
        let (path, color, pos) = match Wallpaper::info(monitor) {
            Ok(i) => i,
            Err(e) => {
                Log::error(&e);
                return None;
            }
        };
        let key = format!("{}|{}|{}|{}", path, color.to_argb() as i32, pos, write_ticks(&path));
        let hit = self.cache.borrow().get(&monitor).filter(|(k, _)| *k == key).map(|(_, img)| img.clone());
        if let Some(img) = hit {
            return Some(img);
        }
        let img = match Wallpaper::render(monitor, &path, color, pos, Wallpaper::SHRINK, true) {
            Ok(b) => Rc::new(b),
            Err(e) => {
                Log::error(&e);
                return None;
            }
        };
        // Replaces (and so frees) any older picture of this monitor.
        self.cache.borrow_mut().insert(monitor, (key, img.clone()));
        Some(img)
    }
    /// Re-reads every wallpaper; raises `changed` if any differs from the cached one.
    pub fn poll(&self) {
        let mut changed = false;
        let monitors: Vec<Rect> = self.cache.borrow().keys().copied().collect();
        for m in monitors {
            let before = self.cache.borrow().get(&m).map(|(k, _)| k.clone());
            self.blurred(m);
            let now = self.cache.borrow().get(&m).map(|(k, _)| k.clone());
            changed |= now.is_some() && now != before;
        }
        if changed {
            self.changed.fire();
        }
    }
    /// Forgets every cached picture (display or theme changed).
    pub fn reset(&self) {
        self.cache.borrow_mut().clear();
        self.changed.fire();
    }
    /// The wallpaper path, background colour and position (IDesktopWallpaper) for the monitor at a rectangle.
    /// (C# let a COMException through to its callers, which caught it; here it is the `Err`.)
    pub(crate) fn info(monitor: Rect) -> windows::core::Result<(String, Color, i32)> {
        unsafe {
            let dw: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
            let n = dw.GetMonitorDevicePathCount()?;
            let mut id: Option<HSTRING> = None;
            for i in 0..n {
                let mid = HSTRING::from(take_pwstr(dw.GetMonitorDevicePathAt(i)?));
                // A failure here (a detached monitor) skips it (C# [PreserveSig]).
                let Ok(r) = dw.GetMonitorRECT(&mid) else { continue };
                if Rect::from_win(r) == monitor {
                    id = Some(mid);
                    break;
                }
            }
            let mut path = String::new();
            if let Some(id) = id {
                path = take_pwstr(dw.GetWallpaper(&id)?);
            }
            let c = dw.GetBackgroundColor()?;
            let pos = dw.GetPosition()?;
            Ok((path, Color::from_colorref(c.0), pos.0))
        }
    }
    /// For --compose: the monitor's wallpaper at full size, not blurred.
    pub fn sharp(&self, monitor: Rect) -> Option<Bitmap> {
        let (path, color, pos) = Wallpaper::info(monitor).ok()?;
        Wallpaper::render(monitor, &path, color, pos, 1, false).ok()
    }
    /// Draws the wallpaper as Windows places it (fill, fit, stretch, tile, centre, span) at 1/`shrink` size, blurred
    /// when `blur`. Fails (C# threw) when the picture cannot be read or decoded, or the bitmap not made.
    pub(crate) fn render(monitor: Rect, path: &str, color: Color, pos: i32, shrink: i32, blur: bool) -> Result<Bitmap, String> {
        let w = (monitor.width / shrink).max(1);
        let h = (monitor.height / shrink).max(1);
        let small = Bitmap::try_new(w, h, PixelFormat::Format32bppArgb).ok_or_else(|| format!("Out of memory ({w} x {h} wallpaper)"))?;
        {
            let mut g = Graphics::from_image(&small);
            g.clear(color);
            g.set_interpolation_mode(InterpolationMode::HighQualityBilinear);
            if !path.is_empty() && Path::new(path).is_file() {
                let src = Wallpaper::load_image(path).ok_or_else(|| format!("The wallpaper {path} could not be read"))?;
                let (iw, ih) = (src.width() as f32, src.height() as f32);
                let (wf, hf, s) = (w as f32, h as f32, shrink as f32);
                match pos {
                    0 => {
                        // centre
                        g.draw_image(&src, RectF::new((wf - iw / s) / 2.0, (hf - ih / s) / 2.0, iw / s, ih / s));
                    }
                    1 => {
                        // tile
                        let mut y = 0.0f32;
                        while y < hf {
                            let mut x = 0.0f32;
                            while x < wf {
                                g.draw_image(&src, RectF::new(x, y, iw / s, ih / s));
                                x += iw / s;
                            }
                            y += ih / s;
                        }
                    }
                    2 => {
                        // stretch
                        g.draw_image(&src, RectF::new(0.0, 0.0, wf, hf));
                    }
                    3 => {
                        // fit
                        let k = (wf / iw).min(hf / ih);
                        g.draw_image(&src, RectF::new((wf - iw * k) / 2.0, (hf - ih * k) / 2.0, iw * k, ih * k));
                    }
                    _ => {
                        // fill, span
                        let k = (wf / iw).max(hf / ih);
                        g.draw_image(&src, RectF::new((wf - iw * k) / 2.0, (hf - ih * k) / 2.0, iw * k, ih * k));
                    }
                }
            }
        }
        if blur {
            Wallpaper::box_blur(&small, 3);
            Wallpaper::box_blur(&small, 3);
            Wallpaper::box_blur(&small, 3);
        }
        Ok(small)
    }
    /// Loads an image without keeping the file open.
    pub(crate) fn load_image(path: &str) -> Option<Bitmap> {
        // Read into memory so the wallpaper file is not kept open.
        Bitmap::from_file(Path::new(path))
    }
    /// One horizontal and one vertical box-blur pass; three passes approximate a gaussian. Blurs a bitmap in place the
    /// way wallpapers are (for --shots).
    pub fn blur(bmp: &Bitmap) {
        Wallpaper::box_blur(bmp, 3);
        Wallpaper::box_blur(bmp, 3);
        Wallpaper::box_blur(bmp, 3);
    }
    /// One box blur of radius `r` (horizontal then vertical).
    pub(crate) fn box_blur(bmp: &Bitmap, r: i32) {
        let (w, h) = (bmp.width(), bmp.height());
        if w <= 0 || h <= 0 {
            return;
        }
        let Some(data) = bmp.lock_bits(Rect::new(0, 0, w, h), ImageLockMode::ReadWrite, PixelFormat::Format32bppArgb) else { return };
        let mut px: Vec<u32> = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            px.extend_from_slice(data.row(y));
        }
        box_blur_pixels(&mut px, w as usize, h as usize, r);
        for y in 0..h {
            let s = (y * w) as usize;
            data.row_mut(y).copy_from_slice(&px[s..s + w as usize]);
        }
    }
}

impl Default for Wallpaper {
    fn default() -> Self {
        Wallpaper::new()
    }
}

/// A string the shell allocated (CoTaskMem), copied and freed.
unsafe fn take_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = unsafe { p.to_string() }.unwrap_or_default();
    unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
    s
}

/// C# `File.Exists(path) ? File.GetLastWriteTimeUtc(path).Ticks : 0` (only compared with itself, as a cache key).
fn write_ticks(path: &str) -> i64 {
    if path.is_empty() {
        return 0;
    }
    let Ok(meta) = std::fs::metadata(path) else { return 0 };
    if !meta.is_file() {
        return 0;
    }
    const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
    match meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()) {
        Some(d) => UNIX_EPOCH_TICKS + (d.as_nanos() / 100) as i64,
        None => 0,
    }
}

/// C# `BoxBlur` on a tight 0xAARRGGBB buffer: a horizontal pass into a copy, then a vertical pass back.
fn box_blur_pixels(px: &mut [u32], w: usize, h: usize, r: i32) {
    let mut tmp = vec![0u32; w * h];
    pass(px, &mut tmp, w, h, r, true);
    pass(&tmp, px, w, h, r, false);
}

/// C# `Pass`: a sliding-window box filter of width 2r+1 over each row (or column), every channel (alpha included,
/// straight colour) on its own, integer averages; edge pixels repeat.
fn pass(src: &[u32], dst: &mut [u32], w: usize, h: usize, r: i32, horizontal: bool) {
    let (outer, inner) = if horizontal { (h, w) } else { (w, h) };
    let at = |o: usize, i: i32| -> u32 {
        let i = i.clamp(0, inner as i32 - 1) as usize;
        if horizontal { src[o * w + i] } else { src[i * w + o] }
    };
    let n = 2 * r + 1;
    for o in 0..outer {
        let (mut sa, mut sr, mut sg, mut sb) = (0i32, 0i32, 0i32, 0i32);
        for i in -r..=r {
            let p = at(o, i);
            sa += (p >> 24) as i32;
            sr += ((p >> 16) & 0xFF) as i32;
            sg += ((p >> 8) & 0xFF) as i32;
            sb += (p & 0xFF) as i32;
        }
        for i in 0..inner {
            let v = ((sa / n) as u32) << 24 | ((sr / n) as u32) << 16 | ((sg / n) as u32) << 8 | (sb / n) as u32;
            let (x, y) = if horizontal { (i, o) } else { (o, i) };
            dst[y * w + x] = v;
            let p_out = at(o, i as i32 - r);
            let p_in = at(o, i as i32 + r + 1);
            sa += (p_in >> 24) as i32 - (p_out >> 24) as i32;
            sr += ((p_in >> 16) & 0xFF) as i32 - ((p_out >> 16) & 0xFF) as i32;
            sg += ((p_in >> 8) & 0xFF) as i32 - ((p_out >> 8) & 0xFF) as i32;
            sb += (p_in & 0xFF) as i32 - (p_out & 0xFF) as i32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_keeps_a_flat_colour() {
        let mut px = vec![0xFF20_4060u32; 9 * 5];
        box_blur_pixels(&mut px, 9, 5, 3);
        assert!(px.iter().all(|&p| p == 0xFF20_4060));
    }

    #[test]
    fn blur_spreads_a_dot_over_seven_pixels_each_way() {
        // One opaque white pixel in the middle of a transparent 15 x 15 image: the horizontal pass spreads it over 7
        // columns at 255/7 = 36, the vertical pass over 7 rows at 36/7 = 5.
        let (w, h) = (15usize, 15usize);
        let mut px = vec![0u32; w * h];
        px[7 * w + 7] = 0xFFFF_FFFF;
        box_blur_pixels(&mut px, w, h, 3);
        assert_eq!(px[7 * w + 7], 0x0505_0505);
        assert_eq!(px[4 * w + 4], 0x0505_0505);
        assert_eq!(px[10 * w + 10], 0x0505_0505);
        assert_eq!(px[3 * w + 7], 0);
        assert_eq!(px[7 * w + 11], 0);
    }

    #[test]
    fn blur_repeats_the_edge_pixels() {
        // A 1-pixel-high row: the left edge is counted 4 times in the first window (clamped), so it dominates.
        let mut px = vec![0xFF00_00FFu32, 0, 0, 0, 0, 0, 0, 0];
        box_blur_pixels(&mut px, 8, 1, 3);
        // Horizontal: 4 x 255 / 7 = 145 (alpha and blue), then the vertical pass over 7 copies of it keeps 145.
        assert_eq!(px[0], 0x9100_0091);
        // At x = 3 the window (0..=6) still holds the edge pixel once: 255 / 7 = 36; at x = 4 it has left.
        assert_eq!(px[3], 0x2400_0024);
        assert_eq!(px[4], 0);
    }

    #[test]
    fn write_ticks_is_zero_for_missing_files() {
        assert_eq!(write_ticks(""), 0);
        assert_eq!(write_ticks("Z:\\no\\such\\wallpaper.jpg"), 0);
    }
}
