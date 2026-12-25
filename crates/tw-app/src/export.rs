//! Export helpers: per-page PNG encoding and HTML export support probing.
//!
//! The engine already renders every page to an RGBA bitmap during previews
//! ([`tw_typst_engine::CompileOutput::pages`]), so PNG export is a pure
//! re-encode; HTML export is probed at compile time and currently reports
//! unsupported (see [`html_export_supported`] for the upstream situation).

use std::io::Cursor;
use std::path::Path;

use image::{ImageBuffer, ImageFormat, Rgba};
use tw_typst_engine::PageImage;

/// Name base for exports of a document that has no file on disk yet.
/// Matches the title-bar fallback (`title_bar::UNTITLED_NAME`) minus the
/// extension, because exported files carry their own `.png` suffix.
const UNTITLED_BASE: &str = "未命名";

/// Encode one engine page bitmap as PNG bytes.
///
/// [`PageImage::rgba`] is straight RGBA8 (pages are fully opaque, so the
/// premultiplied storage of tiny-skia equals straight alpha there), which is
/// exactly the byte order PNG wants; unlike the GPUI bridge no channel swap
/// is applied. Fails when the buffer length does not match the declared
/// pixel dimensions.
pub fn png_bytes(page: &PageImage) -> Result<Vec<u8>, String> {
    let expected = u64::from(page.width_px)
        .checked_mul(u64::from(page.height_px))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| {
            format!(
                "页面尺寸 {}x{} 超出缓冲长度上限",
                page.width_px, page.height_px
            )
        })?;
    if page.rgba.len() as u64 != expected {
        return Err(format!(
            "像素缓冲长度与页面尺寸不符：{}x{} 需要 {} 字节，实得 {} 字节",
            page.width_px,
            page.height_px,
            expected,
            page.rgba.len()
        ));
    }
    let buffer = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(
        page.width_px,
        page.height_px,
        page.rgba.clone(),
    )
    .expect("buffer length verified above");
    let mut bytes = Vec::new();
    buffer
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .map_err(|error| format!("PNG 编码失败：{error}"))?;
    Ok(bytes)
}

/// File name for one exported page: `<文档名>-<页号>.png`, page 1-based.
///
/// The document base is the stem of the file path (a missing, empty, or
/// non-UTF-8 stem falls back to [`UNTITLED_BASE`]). Zero-padding rule: with
/// more than one page the number is zero-padded to the decimal digit count
/// of `total`, so file managers sort pages naturally (`论文-01.png` ...
/// `论文-12.png`); a single page is not padded (`论文-1.png`).
pub fn png_file_stem(document: Option<&Path>, page: usize, total: usize) -> String {
    let base = document
        .and_then(Path::file_stem)
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or(UNTITLED_BASE);
    let number = page.saturating_add(1);
    if total > 1 {
        // Decimal digit count of `total` drives the zero padding.
        let width = usize::try_from(total.checked_ilog10().unwrap_or(0)).unwrap_or(0) + 1;
        format!("{base}-{number:0width$}.png")
    } else {
        format!("{base}-{number}.png")
    }
}

/// Whether HTML export can run in this build.
///
/// Upstream status in typst 0.15.1: the `typst-html` crate ships as an
/// unconditional dependency and `typst::compile::<HtmlDocument>` exists, but
/// `compile_impl` bails out for `Target::Html` unless the *runtime* library
/// feature `Feature::Html` was enabled on the `Library` via
/// `Library::builder().with_features(...)` (see `warn_or_error_for_html` in
/// typst 0.15.1 `src/lib.rs`; there is no cargo feature to toggle). Our
/// engine builds its `Library` with the default (empty) feature set and
/// keeps the compiled world private, so the app layer cannot run a second
/// HTML-target compile, and turning the feature on belongs to
/// `tw-typst-engine` (outside this change) plus a new engine export path.
/// Upstream also still marks HTML export as under active development and
/// incomplete in typst 0.15, so this reports `false` for now.
pub fn html_export_supported() -> bool {
    false
}

/// Serialize the document as a standalone HTML file.
///
/// Currently always fails because [`html_export_supported`] is `false`; the
/// `source` parameter matches the shape a real implementation would take
/// (the main source text handed to an HTML-target compile).
pub fn html_bytes(_source: &str) -> Result<Vec<u8>, String> {
    Err("HTML 导出需要 typst html 特性，暂未启用".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small page helper; pixel data must be `width * height * 4` bytes.
    fn page(width: u32, height: u32, rgba: Vec<u8>) -> PageImage {
        PageImage {
            rgba,
            width_px: width,
            height_px: height,
            width_pt: f64::from(width),
            height_pt: f64::from(height),
        }
    }

    #[test]
    fn png_bytes_starts_with_png_magic() {
        let pixels = vec![
            255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let bytes = png_bytes(&page(2, 2, pixels)).unwrap();
        assert_eq!(
            &bytes[..8],
            &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A],
            "PNG signature is 89 50 4E 47 0D 0A 1A 0A"
        );
    }

    #[test]
    fn png_bytes_roundtrips_dimensions_and_pixels() {
        let pixels = vec![
            255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let bytes = png_bytes(&page(2, 2, pixels)).unwrap();
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (2, 2));
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(decoded.get_pixel(1, 0).0, [0, 255, 0, 255]);
        assert_eq!(decoded.get_pixel(0, 1).0, [0, 0, 255, 255]);
        assert_eq!(decoded.get_pixel(1, 1).0, [255, 255, 255, 255]);
    }

    #[test]
    fn png_bytes_rejects_buffer_size_mismatch() {
        // Declared 4x4 but only one pixel supplied.
        let too_short = page(4, 4, vec![0, 0, 0, 0]);
        assert!(png_bytes(&too_short).is_err());
        // Declared 1x1 but four pixels supplied.
        let too_long = page(1, 1, vec![0; 16]);
        assert!(png_bytes(&too_long).is_err());
        // Empty buffer for a nonzero page.
        let empty = page(2, 1, Vec::new());
        assert!(png_bytes(&empty).is_err());
    }

    #[test]
    fn file_names_use_document_stem_and_one_based_pages() {
        assert_eq!(
            png_file_stem(Some(Path::new("/Users/me/论文.typ")), 2, 5),
            "论文-3.png"
        );
        assert_eq!(png_file_stem(None, 0, 1), "未命名-1.png");
        // A path without a usable stem falls back to the untitled base.
        assert_eq!(png_file_stem(Some(Path::new("")), 0, 1), "未命名-1.png");
        assert_eq!(png_file_stem(Some(Path::new("/")), 0, 1), "未命名-1.png");
        // The `.png` suffix is always included, never a `.typ` remnant.
        assert_eq!(
            png_file_stem(Some(Path::new("notes.txt")), 0, 1),
            "notes-1.png"
        );
    }

    #[test]
    fn file_names_zero_pad_multi_page_exports() {
        // Two-digit totals pad to two digits so lexical order matches page
        // order; a single page never pads.
        assert_eq!(
            png_file_stem(Some(Path::new("论文.typ")), 0, 12),
            "论文-01.png"
        );
        assert_eq!(
            png_file_stem(Some(Path::new("论文.typ")), 11, 12),
            "论文-12.png"
        );
        assert_eq!(
            png_file_stem(Some(Path::new("论文.typ")), 2, 1),
            "论文-3.png"
        );
        assert_eq!(png_file_stem(None, 4, 10), "未命名-05.png");
        // Three-digit totals pad to three digits.
        assert_eq!(png_file_stem(None, 0, 100), "未命名-001.png");
    }

    #[test]
    fn html_export_is_reported_unsupported() {
        assert!(!html_export_supported());
        assert_eq!(
            html_bytes("#v").unwrap_err(),
            "HTML 导出需要 typst html 特性，暂未启用"
        );
    }
}
