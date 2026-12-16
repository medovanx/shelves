//! `--render-icon`: draws the app icon (app.ico and icon-512.png).

use crate::gfx::{Bitmap, Color, Graphics, LinearGradientBrush, LinearGradientMode, PixelFormat, PixelOffsetMode, RectF, SmoothingMode};
use crate::services::Log;
use crate::ui::styling::art::Art;
use std::path::Path;
use windows::Win32::Graphics::GdiPlus::{GdipSaveImageToStream, GpImage, Status};
use windows::Win32::System::Com::{STREAM_SEEK_CUR, STREAM_SEEK_SET};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::GUID;

/// --render-icon <dir>: writes app.ico (16 to 256 px, PNG entries) and icon-512.png from `Art::mark`.
pub struct IconMaker;

/// GDI+'s PNG encoder (`ImageFormat.Png`'s codec).
const PNG_ENCODER: GUID = GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);

impl IconMaker {
    /// Every size in app.ico.
    pub const SIZES: [i32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];

    /// Writes the icon files into `dir`; returns the process exit code (0 on success).
    pub fn run(dir: &Path) -> i32 {
        crate::gfx::startup();
        match IconMaker::write_all(dir) {
            Ok(()) => 0,
            Err(e) => {
                // The C# let the exception end the process.
                Log::error(&e);
                1
            }
        }
    }
    fn write_all(dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut pngs: Vec<Vec<u8>> = Vec::new();
        for &s in &IconMaker::SIZES {
            let bmp = IconMaker::render(s);
            pngs.push(png_bytes(&bmp).ok_or_else(|| format!("The {s} px icon could not be encoded"))?);
        }
        let ico = ico_file(&IconMaker::SIZES, &pngs);
        let path = dir.join("app.ico");
        std::fs::write(&path, ico).map_err(|e| format!("{}: {e}", path.display()))?;
        let big = IconMaker::render(512);
        let path = dir.join("icon-512.png");
        if !big.save_png(&path) {
            return Err(format!("{} could not be written", path.display()));
        }
        Ok(())
    }
    /// The app icon at `n` x `n` pixels: the brand gradient rounded square with the white mark.
    pub fn render(n: i32) -> Bitmap {
        let bmp = Bitmap::with_format(n, n, PixelFormat::Format32bppArgb);
        {
            let mut g = Graphics::from_image(&bmp);
            g.set_smoothing_mode(SmoothingMode::AntiAlias);
            g.set_pixel_offset_mode(PixelOffsetMode::HighQuality);
            g.clear(Color::TRANSPARENT);

            let nf = n as f32;
            let inset = if n <= 24 { 0.0 } else { nf * 0.03 };
            let tile = RectF::new(inset, inset, nf - inset * 2.0, nf - inset * 2.0);
            {
                let path = Art::round_rect(tile, nf * 0.22);
                let grad = LinearGradientBrush::new(tile, Art::BRAND_LIGHT, Art::BRAND_DARK, LinearGradientMode::ForwardDiagonal);
                g.fill_path(&grad, &path);
                let glow = LinearGradientBrush::new(
                    tile,
                    Color::from_argb(46, 255, 255, 255),
                    Color::from_argb(0, 255, 255, 255),
                    LinearGradientMode::Vertical,
                );
                g.fill_path(&glow, &path);
            }
            let m = if n <= 24 { nf * 0.2 } else { nf * 0.22 };
            Art::mark(&mut g, RectF::new(m, m * 1.05, nf - m * 2.0, nf - m * 2.0), Color::WHITE);
        }
        bmp
    }
}

/// C# `bmp.Save(ms, ImageFormat.Png); ms.ToArray()`.
fn png_bytes(bmp: &Bitmap) -> Option<Vec<u8>> {
    unsafe {
        let stream = SHCreateMemStream(None)?;
        if GdipSaveImageToStream(bmp.raw() as *mut GpImage, &stream, &PNG_ENCODER, std::ptr::null()) != Status(0) {
            return None;
        }
        let mut len = 0u64;
        stream.Seek(0, STREAM_SEEK_CUR, Some(&mut len)).ok()?;
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut out = vec![0u8; len as usize];
        let mut read = 0u32;
        stream.Read(out.as_mut_ptr() as *mut _, out.len() as u32, Some(&mut read)).ok().ok()?;
        out.truncate(read as usize);
        Some(out)
    }
}

/// An .ico holding PNG images: ICONDIR (reserved 0, type 1, count), one 16-byte ICONDIRENTRY per image (width and
/// height mod 256, so 256 is 0; no palette; 1 plane; 32 bpp; size; offset), then the PNGs in order. Little-endian.
fn ico_file(sizes: &[i32], pngs: &[Vec<u8>]) -> Vec<u8> {
    let mut w: Vec<u8> = Vec::new();
    w.extend_from_slice(&0u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as i32;
    for (s, png) in sizes.iter().zip(pngs) {
        w.push((s % 256) as u8);
        w.push((s % 256) as u8);
        w.push(0);
        w.push(0);
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&32u16.to_le_bytes());
        w.extend_from_slice(&(png.len() as i32).to_le_bytes());
        w.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as i32;
    }
    for png in pngs {
        w.extend_from_slice(png);
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ico_header_and_entries() {
        let pngs = vec![vec![1u8, 2, 3], vec![4u8; 5]];
        let ico = ico_file(&[16, 256], &pngs);
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 2, 0]);
        // Entry 1: 16 x 16, 1 plane, 32 bpp, 3 bytes at 6 + 32 = 38.
        assert_eq!(&ico[6..22], &[16, 16, 0, 0, 1, 0, 32, 0, 3, 0, 0, 0, 38, 0, 0, 0]);
        // Entry 2: 256 is written as 0; 5 bytes at 41.
        assert_eq!(&ico[22..38], &[0, 0, 0, 0, 1, 0, 32, 0, 5, 0, 0, 0, 41, 0, 0, 0]);
        assert_eq!(&ico[38..], &[1, 2, 3, 4, 4, 4, 4, 4]);
    }

    #[test]
    fn renders_and_encodes_a_png() {
        crate::gfx::startup();
        let bmp = IconMaker::render(32);
        assert_eq!((bmp.width(), bmp.height()), (32, 32));
        // The corner of the rounded tile is transparent, the middle is not.
        assert_eq!(bmp.get_pixel(0, 0).a, 0);
        assert_eq!(bmp.get_pixel(16, 3).a, 255);
        let png = png_bytes(&bmp).expect("png");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }
}
