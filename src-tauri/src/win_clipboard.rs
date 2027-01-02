//! One-transaction Windows clipboard write carrying text AND image flavors.
//!
//! clipboard-rs's `set_text`/`set_image` each open + EmptyClipboard before
//! writing (and its batched `set(Vec<ClipboardContent>)` delegates the image
//! branch back to `set_image`, clearing the batch), so a compound clipboard
//! cannot be written through it. This module opens the clipboard once,
//! empties it once, and sets all flavors with clipboard-win's no-clear raw
//! setter.

use clipboard_win::{Clipboard, formats, raw};
use std::num::NonZeroU32;
use std::sync::OnceLock;

const CF_DIB: u32 = 8;

/// Take the sequence after reading CF_HDROP (which may trigger delayed
/// rendering), but before another application can replace the file list.
pub fn copied_files() -> Option<(Vec<String>, Option<NonZeroU32>)> {
    let _clip = Clipboard::new_attempts(10).ok()?;
    let mut files = Vec::new();
    raw::get_file_list(&mut files).ok()?;
    Some((files, raw::seq_num()))
}

fn can_replace_files(received: Option<NonZeroU32>, current: Option<NonZeroU32>) -> bool {
    received.is_some() && received == current
}

/// False means the clipboard still holds a protected file copy. Checking
/// under OpenClipboard prevents a concurrent Explorer copy between check and write.
pub fn write_text(text: &str, received: Option<NonZeroU32>) -> Result<bool, String> {
    let _clip = Clipboard::new_attempts(10).map_err(|e| format!("open clipboard: {e}"))?;
    if raw::is_format_avail(formats::CF_HDROP)
        && (!can_replace_files(received, raw::seq_num()) || text.is_empty() || text.contains('\0'))
    {
        return Ok(false);
    }
    raw::set_string(text).map_err(|e| format!("set text: {e}"))?;
    Ok(true)
}

#[test]
fn a_new_file_copy_is_protected_even_after_receipt() {
    let original = NonZeroU32::new(91);
    assert!(can_replace_files(original, original));
    assert!(!can_replace_files(original, NonZeroU32::new(92)));
    assert!(!can_replace_files(None, original));
    assert!(!can_replace_files(None, None));
}

/// Registered "PNG" format id (0 = registration failed and PNG bytes are
/// skipped; CF_DIB still carries the image).
fn png_format_id() -> u32 {
    static PNG: OnceLock<u32> = OnceLock::new();
    *PNG.get_or_init(|| unsafe {
        let name: Vec<u16> = "PNG\0".encode_utf16().collect();
        raw::register_raw_format(&name)
            .map(|f| f.get())
            .unwrap_or(0)
    })
}

/// Build a 32bpp bottom-up BGRA CF_DIB (BITMAPINFOHEADER + pixels).
fn build_dib(rgba: &image::RgbaImage) -> Vec<u8> {
    let (w, h) = rgba.dimensions();
    let row_bytes = w as usize * 4;
    let mut out = Vec::with_capacity(40 + row_bytes * h as usize);

    out.extend_from_slice(&40u32.to_le_bytes()); // biSize
    out.extend_from_slice(&(w as i32).to_le_bytes()); // biWidth
    out.extend_from_slice(&(h as i32).to_le_bytes()); // biHeight (positive = bottom-up)
    out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    out.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    out.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    out.extend_from_slice(&(row_bytes as u32 * h).to_le_bytes()); // biSizeImage
    out.extend_from_slice(&[0u8; 16]); // biXPelPerMeter..biClrImportant

    for y in (0..h).rev() {
        for x in 0..w {
            let p = rgba.get_pixel(x, y).0;
            out.extend_from_slice(&[p[2], p[1], p[0], p[3]]); // RGBA -> BGRA
        }
    }
    out
}

/// Write CF_UNICODETEXT + CF_DIB + registered "PNG" in one clipboard
/// transaction. On partial failure the flavors already written stay on the
/// clipboard and the error is returned for the caller's fallback.
pub fn write_compound(text: &str, rgba: &image::RgbaImage, png: &[u8]) -> Result<(), String> {
    if text.is_empty() || png.is_empty() {
        return Err("empty compound payload".to_string());
    }

    let _clip = Clipboard::new_attempts(10).map_err(|e| format!("open clipboard: {e}"))?;
    raw::empty().map_err(|e| format!("empty clipboard: {e}"))?;

    let mut utf16: Vec<u16> = text.encode_utf16().collect();
    utf16.push(0);
    let mut text_bytes = Vec::with_capacity(utf16.len() * 2);
    for unit in &utf16 {
        text_bytes.extend_from_slice(&unit.to_le_bytes());
    }
    raw::set_without_clear(formats::CF_UNICODETEXT, &text_bytes)
        .map_err(|e| format!("set CF_UNICODETEXT: {e}"))?;

    let dib = build_dib(rgba);
    raw::set_without_clear(CF_DIB, &dib).map_err(|e| format!("set CF_DIB: {e}"))?;

    let png_id = png_format_id();
    if png_id != 0 {
        // Browsers and modern editors prefer the verbatim PNG bytes over
        // the DIB; mirrors clipboard-rs's set_image flavor pair.
        raw::set_without_clear(png_id, png).map_err(|e| format!("set PNG format: {e}"))?;
    }

    Ok(())
}
