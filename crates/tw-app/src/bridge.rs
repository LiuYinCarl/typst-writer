//! Conversions at the seams between engine output, LSP types and GPUI
//! images, plus the application data directory lookup.
//!
//! Pure functions with unit tests; no GPUI rendering beyond `RenderImage`
//! construction.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{Pixels, RenderImage, px};
use image::{Frame, ImageBuffer, Rgba};
use tw_text::Utf16Pos;

/// Swizzle an RGBA8 buffer to BGRA8 (the format `RenderImage` expects).
///
/// Only R and B channels swap; G and A stay in place. A trailing partial
/// pixel (input length not a multiple of 4) is copied verbatim.
pub fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut out = rgba.to_vec();
    let (pixels, _tail) = out.as_chunks_mut::<4>();
    for px in pixels {
        px.swap(0, 2);
    }
    out
}

/// Build a GPUI `RenderImage` from an engine page bitmap.
pub fn page_to_render_image(page: &tw_typst_engine::PageImage) -> Result<Arc<RenderImage>, String> {
    let bgra = rgba_to_bgra(&page.rgba);
    let buffer = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(page.width_px, page.height_px, bgra)
        .ok_or_else(|| {
            format!(
                "page pixel buffer size mismatch: expected {}x{}",
                page.width_px, page.height_px
            )
        })?;
    let frame = Frame::new(buffer);
    Ok(Arc::new(RenderImage::new(vec![frame])))
}

/// Convert a byte range in `text` to an LSP (UTF-16) range.
pub fn byte_range_to_lsp_range(
    text: &str,
    range: std::ops::Range<usize>,
) -> Option<lsp_types::Range> {
    let start = tw_text::byte_to_utf16_pos(text, range.start)?;
    let end = tw_text::byte_to_utf16_pos(text, range.end)?;
    Some(lsp_range(start, end))
}

/// Convert a byte range in `text` to an LSP (UTF-16) range for display.
/// Where [`byte_range_to_lsp_range`] rejects a range that does not fit
/// `text`, this pulls it back onto the text -- an end past the end or
/// inside a multi-byte character lands on the nearest earlier boundary --
/// so a diagnostic that outlived the edit that invalidated it shows
/// displaced for a moment instead of not at all.
pub fn clamped_byte_range_to_lsp_range(
    text: &str,
    range: std::ops::Range<usize>,
) -> lsp_types::Range {
    lsp_range(
        tw_text::byte_to_utf16_pos_clamped(text, range.start),
        tw_text::byte_to_utf16_pos_clamped(text, range.end),
    )
}

/// Convert an LSP (UTF-16) range to a byte range in `text`.
// Currently exercised by tests only; needed for future preview-side source
// highlighting.
#[allow(dead_code)]
pub fn lsp_range_to_byte_range(
    text: &str,
    range: lsp_types::Range,
) -> Option<std::ops::Range<usize>> {
    let start = utf16_pos_to_byte(text, range.start)?;
    let end = utf16_pos_to_byte(text, range.end)?;
    Some(start..end)
}

#[allow(dead_code)]
fn utf16_pos_to_byte(text: &str, pos: lsp_types::Position) -> Option<usize> {
    tw_text::utf16_pos_to_byte(
        text,
        Utf16Pos {
            line: pos.line,
            character: pos.character,
        },
    )
}

fn lsp_range(start: Utf16Pos, end: Utf16Pos) -> lsp_types::Range {
    lsp_types::Range {
        start: lsp_types::Position {
            line: start.line,
            character: start.character,
        },
        end: lsp_types::Position {
            line: end.line,
            character: end.character,
        },
    }
}

/// Default application data directory (macOS-first, with Windows and Unix
/// fallbacks).
///
/// Tests and experimental runs set `TW_APP_DATA_DIR` to redirect settings and
/// symbol-usage storage away from the user's real directory.
pub fn app_data_dir() -> Option<PathBuf> {
    app_data_dir_with(std::env::var_os("TW_APP_DATA_DIR").as_deref())
}

/// [`app_data_dir`] with the override given explicitly, so the rule stays
/// testable without touching process state.
pub fn app_data_dir_with(override_dir: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    if let Some(dir) = override_dir {
        return Some(PathBuf::from(dir));
    }
    #[cfg(target_os = "windows")]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return Some(PathBuf::from(appdata).join("typst-writer"));
    }
    let home = std::env::var_os("HOME")?;
    let mut path = PathBuf::from(home);
    if cfg!(target_os = "macos") {
        path.push("Library/Application Support/typst-writer");
    } else {
        path.push(".config/typst-writer");
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_to_bgra_swaps_red_and_blue() {
        assert_eq!(rgba_to_bgra(&[255, 0, 0, 255]), vec![0, 0, 255, 255]);
        assert_eq!(rgba_to_bgra(&[0, 255, 0, 128]), vec![0, 255, 0, 128]);
        assert_eq!(
            rgba_to_bgra(&[1, 2, 3, 4, 5, 6, 7, 8]),
            vec![3, 2, 1, 4, 7, 6, 5, 8]
        );
    }

    #[test]
    fn rgba_to_bgra_keeps_partial_tail() {
        assert_eq!(rgba_to_bgra(&[1, 2, 3, 4, 9]), vec![3, 2, 1, 4, 9]);
        assert_eq!(rgba_to_bgra(&[]), Vec::<u8>::new());
    }

    #[test]
    fn page_to_render_image_roundtrip() {
        let page = tw_typst_engine::PageImage {
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 255],
            width_px: 2,
            height_px: 1,
            width_pt: 2.0,
            height_pt: 1.0,
        };
        let img = page_to_render_image(&page).unwrap();
        assert_eq!(
            img.size(0),
            gpui::size(gpui::DevicePixels(2), gpui::DevicePixels(1))
        );
        // Stored BGRA: first pixel bytes are [0, 0, 255, 255].
        assert_eq!(img.as_bytes(0).unwrap(), &[0, 0, 255, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn page_to_render_image_rejects_bad_size() {
        let page = tw_typst_engine::PageImage {
            rgba: vec![0, 0, 0, 0],
            width_px: 4,
            height_px: 4,
            width_pt: 1.0,
            height_pt: 1.0,
        };
        assert!(page_to_render_image(&page).is_err());
    }

    #[test]
    fn lsp_range_conversion_roundtrip_with_cjk() {
        let text = "你好 world\n第二行";
        let range = 3..9; // 好 + " worl"
        let lsp = byte_range_to_lsp_range(text, range.clone()).unwrap();
        assert_eq!(lsp.start.line, 0);
        assert_eq!(lsp.start.character, 1);
        assert_eq!(lsp.end.line, 0);
        // Bytes 3..9 = 好 + " wo" -> UTF-16 columns 1..5.
        assert_eq!(lsp.end.character, 5);
        let back = lsp_range_to_byte_range(text, lsp).unwrap();
        assert_eq!(back, range);
    }

    #[test]
    fn lsp_range_conversion_rejects_invalid() {
        let text = "ab";
        let bad = lsp_types::Range {
            start: lsp_types::Position {
                line: 5,
                character: 0,
            },
            end: lsp_types::Position {
                line: 5,
                character: 1,
            },
        };
        assert!(lsp_range_to_byte_range(text, bad).is_none());
        assert!(byte_range_to_lsp_range(text, 0..1).is_some());
        assert!(byte_range_to_lsp_range(text, 0..2).is_some());
        assert!(byte_range_to_lsp_range(text, 0..3).is_none());
    }

    #[test]
    fn clamped_lsp_range_pulls_a_stale_range_onto_the_text() {
        // 你 takes bytes 0..3 and one UTF-16 unit, 好 3..6 and one.
        let text = "你好";
        let stale = clamped_byte_range_to_lsp_range(text, 1..9);
        assert_eq!((stale.start.line, stale.start.character), (0, 0));
        assert_eq!((stale.end.line, stale.end.character), (0, 2));
        // A range that fits converts exactly like the strict form.
        assert_eq!(
            clamped_byte_range_to_lsp_range(text, 3..6),
            byte_range_to_lsp_range(text, 3..6).unwrap()
        );
    }

    #[test]
    fn app_data_dir_under_home() {
        let dir = app_data_dir().expect("HOME should be set in tests");
        let home = std::env::var("HOME").unwrap();
        assert!(dir.starts_with(home));
        assert!(dir.ends_with("typst-writer"));
    }

    #[test]
    fn app_data_dir_with_prefers_the_override() {
        let dir = app_data_dir_with(Some("/tmp/tw-test-data".as_ref()))
            .expect("an override always resolves");
        assert_eq!(dir, PathBuf::from("/tmp/tw-test-data"));
        // No override falls through to HOME.
        if std::env::var_os("TW_APP_DATA_DIR").is_none() {
            let fallback = app_data_dir_with(None).expect("HOME should be set in tests");
            assert!(fallback.ends_with("typst-writer"));
        }
    }
}

/// Compute the on-screen size for a rendered page.
///
/// `pane_w` is the measured preview pane width in logical pixels; `zoom`
/// scales it. The page keeps its aspect ratio (`page_w`/`page_h` are the
/// page's size in logical pixels, i.e. bitmap pixels divided by
/// `pixel_per_pt`). The result is clamped so degenerate inputs cannot
/// produce zero-size elements.
pub fn display_page_size(pane_w: Pixels, zoom: f32, page_w: f64, page_h: f64) -> (Pixels, Pixels) {
    let zoom = if zoom.is_finite() {
        zoom.clamp(0.25, 4.0)
    } else {
        1.0
    };
    let width = (pane_w.to_f64() * f64::from(zoom)).max(120.0);
    let width = width.min(4000.0);
    let ratio = page_h / page_w.max(1.0);
    let height = (width * ratio.max(0.1)).min(20000.0);
    (px(width as f32), px(height as f32))
}

/// Map a click in display coordinates (logical pixels) back to the rendered
/// page bitmap's pixel coordinates.
///
/// `CompileOutput::jump_from_click` expects bitmap pixels at the engine's
/// render resolution, while the preview scales the image to fit the pane and
/// apply zoom. Without this inverse scale, click-to-source jumps drift toward
/// the top-left whenever the displayed size differs from the bitmap size.
pub fn display_point_to_page_pixel(
    local_x: f64,
    local_y: f64,
    display_w: f64,
    display_h: f64,
    page_w_px: u32,
    page_h_px: u32,
) -> Option<(f64, f64)> {
    if page_w_px == 0
        || page_h_px == 0
        || !local_x.is_finite()
        || !local_y.is_finite()
        || !display_w.is_finite()
        || !display_h.is_finite()
        || display_w <= 0.0
        || display_h <= 0.0
    {
        return None;
    }
    let x = local_x * f64::from(page_w_px) / display_w;
    let y = local_y * f64::from(page_h_px) / display_h;
    (x.is_finite() && y.is_finite()).then_some((x, y))
}

#[cfg(test)]
mod sizing_tests {
    use super::*;

    #[test]
    fn fits_pane_width_and_keeps_aspect() {
        let (w, h) = display_page_size(px(900.0), 1.0, 595.0, 842.0);
        assert_eq!(w, px(900.0));
        // 900 * 842/595 = 1273.6...
        assert!((h.to_f64() - 900.0 * 842.0 / 595.0).abs() < 0.01);
    }

    #[test]
    fn zoom_scales_both_dimensions() {
        let (w1, h1) = display_page_size(px(900.0), 1.0, 595.0, 842.0);
        let (w2, h2) = display_page_size(px(900.0), 2.0, 595.0, 842.0);
        assert!((w2.to_f64() / w1.to_f64() - 2.0).abs() < 0.001);
        assert!((h2.to_f64() / h1.to_f64() - 2.0).abs() < 0.001);
    }

    #[test]
    fn degenerate_inputs_are_clamped() {
        // Non-finite zoom falls back to 1.0.
        let (w, _) = display_page_size(px(900.0), f32::NAN, 595.0, 842.0);
        assert_eq!(w, px(900.0));
        // Degenerate page width still yields a positive height.
        let (_, h) = display_page_size(px(900.0), 1.0, 0.0, 842.0);
        assert!(h.to_f64() > 0.0);
        // Minimum width clamp.
        let (w, _) = display_page_size(px(10.0), 0.1, 595.0, 842.0);
        assert_eq!(w, px(120.0));
    }

    #[test]
    fn display_click_is_scaled_back_to_page_bitmap_pixels() {
        // A 1190x1680 bitmap shown at half size in a 595x840 viewport.
        let (x, y) = display_point_to_page_pixel(297.5, 420.0, 595.0, 840.0, 1190, 1680).unwrap();
        assert!((x - 595.0).abs() < f64::EPSILON);
        assert!((y - 840.0).abs() < f64::EPSILON);

        let (x, y) = display_point_to_page_pixel(0.0, 0.0, 595.0, 840.0, 1190, 1680).unwrap();
        assert_eq!((x, y), (0.0, 0.0));
    }

    #[test]
    fn display_click_scaling_rejects_degenerate_dimensions() {
        assert!(display_point_to_page_pixel(0.0, 0.0, 0.0, 100.0, 10, 10).is_none());
        assert!(display_point_to_page_pixel(0.0, 0.0, 100.0, 100.0, 0, 10).is_none());
        assert!(display_point_to_page_pixel(f64::NAN, 0.0, 100.0, 100.0, 10, 10).is_none());
    }
}
